//! Execute [`EngineCommand`]s via [`CommandDispatcher`] and feed resulting events back into the engine.

use crate::adapter_gate::{defer_speculative_tree_if_needed, try_release_deferred};
use crate::failure_attribution::{attribution_bundle_for_batch, merge_attribution_into_failed};
use crate::failure_case::blame_case_for_batch;
use crate::failure_pipeline::{
    journal_failure_pipeline, run_failure_pipeline, run_failure_pipeline_on_case,
};
use crate::host_ci::HostCi;
use crate::host_sync::tip_failed_tests_from_store;
use crate::isolation_evidence::{
    apply_evidence, deferred_failed_batches, evidence_from_journal, isolating_run_line,
    last_target_health, pending_tip_runs, target_run_line, PendingTipRun, RunResult,
    TARGET_HEALTH_COMPLETE, TARGET_HEALTH_DISPATCH_FAILED, TARGET_HEALTH_STARTED,
};
use crate::ordered_validation::{
    hold_for_order, order_prefix, order_receipt, verified_order, MISSING_ORDERED_WORKFLOW,
};
use crate::run_loop::{RunOptions, DEFAULT_TARGET_RECHECK_SECS};
use crate::state_store::{JournalLine, StateStore};
use crate::write_mode::RunWriteMode;
use coalesce_connectors::{
    observed_from_depot_jobs, observed_with_retry_pass, DepotConnector, GitHubConnector,
    MemoryConnector,
};
use coalesce_effects::{CiRunId, CiStatus, CommandDispatcher, EffectsError, NotifyPort, VcsPort};
use coalesce_engine::reconcile::{HostReconcileView, HostSuiteState};
use coalesce_engine::{BatchId, Engine, EngineCommand, EngineEvent, PullRequestId, Revision};
use coalesce_parser::pytest_node_ids_match;
use std::collections::{HashMap, VecDeque};
use std::time::Duration;
use thiserror::Error;

fn shadow_observe_events_for_skipped(
    host: &HostReconcileView,
    cmd: &EngineCommand,
) -> Vec<EngineEvent> {
    match cmd {
        EngineCommand::StartBatch { batch, .. } => host
            .batch_runs
            .iter()
            .find(|r| r.batch == *batch)
            .and_then(|r| r.revision.clone())
            .map(|revision| {
                vec![EngineEvent::BatchRevisionReady {
                    batch: *batch,
                    revision,
                }]
            })
            .unwrap_or_default(),
        EngineCommand::RunCi { batch, .. } => host
            .batch_runs
            .iter()
            .find(|r| r.batch == *batch)
            .map(|r| match &r.suite {
                HostSuiteState::Passed => vec![EngineEvent::BatchCiPassed { batch: *batch }],
                HostSuiteState::Failed { reason, kind } => vec![EngineEvent::BatchCiFailed {
                    batch: *batch,
                    reason: reason.clone(),
                    kind: *kind,
                    culprit_belief: None,
                    failure_evidence: None,
                }],
                _ => vec![],
            })
            .unwrap_or_default(),
        EngineCommand::LandTestedRevision { pull_requests, .. } => pull_requests
            .iter()
            .filter(|pr| host.merged_pull_requests.contains(pr))
            .map(|pr| EngineEvent::MergeSucceeded { pr: *pr })
            .collect(),
        _ => vec![],
    }
}

pub type HostDispatcher = CommandDispatcher<GitHubConnector, DepotConnector, GitHubConnector>;

pub type GitHubActionsDispatcher =
    CommandDispatcher<GitHubConnector, GitHubConnector, GitHubConnector>;

#[allow(clippy::large_enum_variant)]
pub enum HostDispatcherKind {
    Depot(HostDispatcher),
    Actions(GitHubActionsDispatcher),
}

impl HostDispatcherKind {
    pub async fn dispatch(&self, cmd: EngineCommand) -> Result<Vec<EngineEvent>, EffectsError> {
        match self {
            HostDispatcherKind::Depot(d) => d.dispatch(cmd).await,
            HostDispatcherKind::Actions(d) => d.dispatch(cmd).await,
        }
    }
}

#[derive(Debug, Error)]
pub enum CommandExecError {
    #[error("engine: {0}")]
    Engine(#[from] coalesce_engine::EngineError),
    #[error("effects: {0}")]
    Effects(#[from] EffectsError),
    #[error("state: {0}")]
    State(#[from] crate::state_store::StateStoreError),
    #[error("failure pipeline: {0}")]
    Failure(#[from] crate::failure_pipeline::FailurePipelineError),
}

fn journal_command(
    store: &StateStore,
    kind: &str,
    cmd: &EngineCommand,
) -> Result<(), CommandExecError> {
    store.append_journal(&JournalLine {
        kind: kind.into(),
        detail: serde_json::json!({ "cmd": format!("{:?}", cmd) }),
    })?;
    Ok(())
}

fn batch_pr_heads_from_journal(
    store: &StateStore,
    batch: coalesce_engine::BatchId,
) -> Result<std::collections::HashMap<u64, Revision>, EffectsError> {
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    for line in journal.iter() {
        if line.kind != "batch_pr_heads" {
            continue;
        }
        if line.detail.get("batch").and_then(|v| v.as_u64()) != Some(batch.0 as u64) {
            continue;
        }
        let Some(map) = line.detail.get("heads").and_then(|v| v.as_object()) else {
            continue;
        };
        let mut out = std::collections::HashMap::new();
        for (k, v) in map {
            if let (Ok(pr), Some(sha)) = (k.parse::<u64>(), v.as_str()) {
                out.insert(pr, Revision(sha.to_string()));
            }
        }
        return Ok(out);
    }
    Ok(std::collections::HashMap::new())
}

async fn journal_batch_pr_heads(
    store: &StateStore,
    github: &GitHubConnector,
    engine: &Engine,
    batch: coalesce_engine::BatchId,
) -> Result<(), EffectsError> {
    if !batch_pr_heads_from_journal(store, batch)?.is_empty() {
        return Ok(());
    }
    let prs = engine
        .snapshot()
        .batches
        .iter()
        .find(|b| b.id == batch)
        .map(|b| b.pull_requests.clone())
        .unwrap_or_default();
    let mut heads = serde_json::Map::new();
    for pr in prs {
        let sha = github.pull_head_sha(pr).await?;
        heads.insert(pr.0.to_string(), serde_json::Value::String(sha.0));
    }
    store
        .append_journal(&JournalLine {
            kind: "batch_pr_heads".into(),
            detail: serde_json::json!({ "batch": batch.0, "heads": heads }),
        })
        .map_err(|e| EffectsError::Vcs(e.to_string()))?;
    Ok(())
}

pub(crate) async fn held_pull_request_events(
    store: &StateStore,
    github: &GitHubConnector,
    engine: &Engine,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let snapshot = engine.snapshot();
    let mut events = Vec::new();
    let journal = store
        .read_journal()
        .map_err(|error| EffectsError::Ci(error.to_string()))?;
    for &pr in &snapshot.held_until_target_moves {
        let Ok((closed, merged, head)) = github.pull_state_and_head(pr).await else {
            // A failed read is retried next tick. It is not evidence of a changed PR.
            continue;
        };
        if merged {
            events.push(EngineEvent::MergeSucceeded { pr });
        } else if closed {
            events.push(EngineEvent::Dequeue {
                pr,
                reason: "held pull request closed".into(),
            });
        } else if ranked_hold_resolved(snapshot, pr, &journal) {
            events.push(EngineEvent::HeldPullRequestUpdated { pr });
        } else if let Some(batch) = snapshot
            .batches
            .iter()
            .rev()
            .find(|b| b.pull_requests.contains(&pr))
        {
            if batch_pr_heads_from_journal(store, batch.id)?
                .get(&pr.0)
                .is_some_and(|tested| tested != &head)
            {
                events.push(EngineEvent::HeldPullRequestUpdated { pr });
            }
        }
    }
    Ok(events)
}

async fn batch_pr_head_drift_events(
    store: &StateStore,
    github: &GitHubConnector,
    batch: BatchId,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let recorded = batch_pr_heads_from_journal(store, batch)?;
    let mut events = Vec::new();
    for (pr_num, rev) in recorded {
        let pr = PullRequestId(pr_num);
        let live = github.pull_head_sha(pr).await?;
        if live != rev {
            events.push(EngineEvent::Dequeue {
                pr,
                reason: format!(
                    "PR head changed during batch testing (was {}, now {})",
                    rev.0, live.0
                ),
            });
        }
    }
    Ok(events)
}

async fn dispatch_land_tested(
    store: &StateStore,
    github: &GitHubConnector,
    engine: &Engine,
    batch: coalesce_engine::BatchId,
    pull_requests: Vec<coalesce_engine::PullRequestId>,
) -> Result<Vec<EngineEvent>, EffectsError> {
    if let Some(batch_row) = engine.snapshot().batches.iter().find(|b| b.id == batch) {
        if let Some(tested_base) = &batch_row.tested_base_revision {
            let live = github.target_branch_tip().await?;
            if tested_base != &live {
                return Ok(vec![EngineEvent::TargetBranchAdvanced {
                    revision: live,
                    force: false,
                }]);
            }
        }
    }
    let heads = batch_pr_heads_from_journal(store, batch)?;
    let mut events = Vec::with_capacity(pull_requests.len());
    for pr in pull_requests {
        if github.pull_merged_on_target(pr).await? {
            events.push(EngineEvent::MergeSucceeded { pr });
            continue;
        }
        if !github.pull_request_armed(pr).await? {
            events.push(EngineEvent::MergeFailed {
                pr,
                reason: "PR no longer armed on merge queue".into(),
            });
            continue;
        }
        match github.merge_pull_request(pr, heads.get(&pr.0)).await {
            Ok(()) => events.push(EngineEvent::MergeSucceeded { pr }),
            Err(e) => {
                if github.pull_merged_on_target(pr).await? {
                    events.push(EngineEvent::MergeSucceeded { pr });
                    continue;
                }
                if dispatch_error_deferrable(&e).is_some() {
                    return Err(e);
                }
                events.push(EngineEvent::MergeFailed {
                    pr,
                    reason: e.to_string(),
                });
            }
        }
    }
    Ok(events)
}

fn latest_ci_run_for_batch(
    store: &StateStore,
    batch: coalesce_engine::BatchId,
) -> Result<Option<CiRunId>, EffectsError> {
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    let mut last = None;
    for line in &journal {
        if line.kind == "ci_run_started"
            && line.detail.get("batch").and_then(|v| v.as_u64()) == Some(batch.0 as u64)
        {
            if let Some(run) = line.detail.get("run").and_then(|v| v.as_str()) {
                last = Some(CiRunId(run.to_string()));
            }
        }
    }
    Ok(last)
}

fn graph_cleared_isolated_failure(
    store: &StateStore,
    batch: BatchId,
    pr: u64,
    failures: &[String],
) -> Result<bool, EffectsError> {
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    Ok(!failures.is_empty()
        && failures.iter().all(|failure| {
            journal
                .iter()
                .rev()
                .find(|line| {
                    line.kind == "graph_suspect_rank"
                        && line.detail["batch"].as_u64() == Some(u64::from(batch.0))
                        && line.detail["failed"].as_str() == Some(failure.as_str())
                })
                .is_some_and(|line| {
                    line.detail["eliminated_prs"].as_array().is_some_and(|prs| {
                        prs.iter().any(|candidate| candidate.as_u64() == Some(pr))
                    })
                })
        }))
}

fn batch_failed_from_journal(
    store: &StateStore,
    batch: coalesce_engine::BatchId,
) -> Result<Vec<String>, EffectsError> {
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    for line in journal.iter().rev() {
        if line.kind != "failure_observed" {
            continue;
        }
        if line.detail.get("batch").and_then(|v| v.as_u64()) != Some(batch.0 as u64) {
            continue;
        }
        let failed = line
            .detail
            .get("batch_failed")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        return Ok(failed);
    }
    Ok(Vec::new())
}

fn journal_failure_observed(
    store: &StateStore,
    batch: coalesce_engine::BatchId,
    run: &CiRunId,
    observed: &coalesce_connectors::ObservedCiFailure,
) -> Result<(), EffectsError> {
    store
        .append_journal(&JournalLine {
            kind: "failure_observed".into(),
            detail: serde_json::json!({
                "batch": batch.0,
                "run": run.0,
                "batch_failed": observed.batch_failed,
                "failed_jobs": observed.failed_jobs,
                "develop_failed": observed.develop_failed,
                "deterministic": observed.deterministic,
                "log_len": observed.log_excerpt.len(),
            }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    Ok(())
}

fn journal_failure_attribution(
    store: &StateStore,
    batch: coalesce_engine::BatchId,
    bundle: &coalesce_effects::FailureAttributionBundle,
) -> Result<(), EffectsError> {
    store
        .append_journal(&JournalLine {
            kind: "failure_attribution".into(),
            detail: serde_json::json!({
                "batch": batch.0,
                "order": bundle.belief.order,
                "scores": bundle.belief.scores,
                "evidence_deltas": bundle.failure_evidence.deltas,
            }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    Ok(())
}

async fn ci_observed_failure(
    ci: &HostCi<'_>,
    run: &CiRunId,
) -> Result<(coalesce_connectors::ObservedCiFailure, String), EffectsError> {
    let log_text = ci
        .fetch_run_log(run)
        .await
        .map(|l| l.text)
        .unwrap_or_default();
    let jobs = match ci {
        HostCi::Depot(d) => d.per_job_results(run).await.unwrap_or_default(),
        HostCi::GitHubActions(_) => Vec::new(),
    };
    let mut observed = observed_from_depot_jobs(&jobs, &log_text);
    if observed.batch_failed.is_empty() {
        if let HostCi::GitHubActions(github) = ci {
            observed.failed_jobs = github.failed_ci_jobs(run).await.unwrap_or_default();
            observed.batch_failed.clone_from(&observed.failed_jobs);
        }
    }
    Ok((observed, log_text))
}

fn named_batch_tests(log: &str) -> Vec<String> {
    coalesce_parser::digest_ci_log(log)
        .primary_failures
        .iter()
        .filter(|reference| coalesce_parser::failure_entry_file(reference).is_some())
        .map(coalesce_parser::failure_reference_id)
        .collect()
}

fn repeated_test_failures(first: &[String], retry: &[String]) -> Vec<String> {
    first
        .iter()
        .filter(|name| is_repeatable_failure_identity(name) && retry.contains(name))
        .cloned()
        .collect()
}

fn is_repeatable_failure_identity(name: &str) -> bool {
    let reference = coalesce_parser::parse_failure_reference(name);
    coalesce_parser::failure_entry_file(&reference).is_some_and(|file| {
        reference.kind != coalesce_parser::FailureKind::TestFile
            || !coalesce_parser::has_vitest_source_extension(file)
    })
}

pub(crate) fn flake_confirmation_tests(
    lines: &[JournalLine],
    batch: BatchId,
) -> Option<Vec<String>> {
    let line = lines.iter().rev().find(|line| {
        line.kind == "flake_target_confirmation_required"
            && line.detail["batch"].as_u64() == Some(u64::from(batch.0))
            && line.detail["solo_failures"]
                .as_u64()
                .is_some_and(|count| count >= 3)
    })?;
    let tests: Vec<_> = line.detail["tests"]
        .as_array()?
        .iter()
        .filter_map(|test| {
            test.as_str()
                .filter(|name| is_repeatable_failure_identity(name))
                .map(str::to_owned)
        })
        .collect();
    (!tests.is_empty()).then_some(tests)
}

fn recurring_flake(
    lines: &[JournalLine],
    batch: BatchId,
    heads: &HashMap<u64, Revision>,
    tests: &[String],
) -> bool {
    lines
        .iter()
        .filter(|line| {
            line.kind == "flake_rerun_passed"
                && line.detail["batch"].as_u64() != Some(u64::from(batch.0))
        })
        .any(|line| {
            let same_head = heads.iter().any(|(pr, head)| {
                line.detail["heads"][pr.to_string()].as_str() == Some(head.0.as_str())
            });
            same_head
                && line.detail["tests"].as_array().is_some_and(|previous| {
                    previous
                        .iter()
                        .filter_map(|test| test.as_str())
                        .any(|test| tests.iter().any(|current| current == test))
                })
        })
}

async fn comment_on_flake(
    store: &StateStore,
    github: &GitHubConnector,
    opts: &RunOptions<'_>,
    pr: u64,
    tests: &[String],
    journal: &[JournalLine],
) -> Result<(), EffectsError> {
    if !opts.write_mode.writes_github_outcomes()
        || tests.is_empty()
        || journal.iter().any(|line| {
            line.kind == "flake_comment_attempted" && line.detail["pr"].as_u64() == Some(pr)
        })
    {
        return Ok(());
    }
    // Mark the attempt before posting so a retry after an ambiguous response cannot double-post.
    store
        .append_journal(&JournalLine {
            kind: "flake_comment_attempted".into(),
            detail: serde_json::json!({ "pr": pr, "tests": tests }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    if let Err(error) = github.post_flake_comment(PullRequestId(pr), tests).await {
        tracing::warn!(pr, %error, "could not confirm flake comment");
    }
    Ok(())
}

/// Positive graph evidence for the same PR head can survive a passing isolated retry.
/// A tie or mere presence in the suspect list does not implicate the PR.
fn ranked_failed_tests(journal: &[JournalLine], pr: u64, head: &Revision) -> Vec<String> {
    let matching_batches: std::collections::HashSet<_> = journal
        .iter()
        .filter(|line| {
            line.kind == "batch_pr_heads"
                && line.detail["heads"][pr.to_string()].as_str() == Some(head.0.as_str())
        })
        .filter_map(|line| line.detail["batch"].as_u64())
        .collect();
    let mut tests: Vec<_> = journal
        .iter()
        .filter(|line| {
            line.kind == "graph_suspect_rank"
                && line.detail["batch"]
                    .as_u64()
                    .is_some_and(|id| matching_batches.contains(&id))
        })
        .filter(|line| {
            let Some(suspects) = line.detail["suspects"].as_array() else {
                return false;
            };
            let scores = suspects.iter().filter_map(|candidate| {
                Some((candidate["pr"].as_u64()?, candidate["score"].as_f64()?))
            });
            let score = scores
                .clone()
                .find_map(|(id, score)| (id == pr).then_some(score));
            score.is_some_and(|score| {
                score > 0.0
                    && scores
                        .filter(|(id, _)| *id != pr)
                        .all(|(_, other)| score > other)
            })
        })
        .filter_map(|line| line.detail["failed"].as_str())
        .filter(|test| is_repeatable_failure_identity(test))
        .map(str::to_owned)
        .collect();
    tests.sort();
    tests.dedup();
    tests
}

fn proven_ranked_isolated_failures(
    journal: &[JournalLine],
    pr: u64,
    head: &Revision,
    target: &Revision,
) -> Vec<String> {
    let target_passed = journal
        .iter()
        .rev()
        .find(|line| {
            (line.kind == TARGET_HEALTH_COMPLETE
                && line.detail["revision"].as_str() == Some(&target.0))
                || (line.kind == crate::isolation_evidence::TARGET_RUN
                    && line.detail["target_revision"].as_str() == Some(&target.0))
        })
        .and_then(|line| line.detail["passed"].as_bool())
        == Some(true);
    if !target_passed {
        return Vec::new();
    }
    let failed_tests: std::collections::HashSet<_> = journal
        .iter()
        .filter(|line| {
            line.kind == "ranked_solo_failure"
                && line.detail["pr"].as_u64() == Some(pr)
                && line.detail["head"].as_str() == Some(&head.0)
                && line.detail["target"].as_str() == Some(&target.0)
        })
        .filter_map(|line| line.detail["tests"].as_array())
        .flatten()
        .filter_map(|test| test.as_str())
        .collect();
    ranked_failed_tests(journal, pr, head)
        .into_iter()
        .filter(|test| failed_tests.contains(test.as_str()))
        .collect()
}

fn journal_ranked_solo_failure(
    store: &StateStore,
    engine: &Engine,
    batch: BatchId,
    run: &CiRunId,
    heads: &HashMap<u64, Revision>,
    tests: &[String],
    journal: &[JournalLine],
) -> Result<(), EffectsError> {
    let Some(pr) = isolated_pr(engine, batch) else {
        return Ok(());
    };
    let Some(head) = heads.get(&pr) else {
        return Ok(());
    };
    let Some(target) = engine
        .snapshot()
        .batches
        .iter()
        .find(|row| row.id == batch)
        .and_then(|row| row.tested_base_revision.as_ref())
    else {
        return Ok(());
    };
    let tests: Vec<_> = tests
        .iter()
        .filter(|test| is_repeatable_failure_identity(test))
        .collect();
    if tests.is_empty()
        || journal.iter().any(|line| {
            line.kind == "ranked_solo_failure" && line.detail["run"].as_str() == Some(&run.0)
        })
    {
        return Ok(());
    }
    store.append_journal(&JournalLine {
        kind: "ranked_solo_failure".into(),
        detail: serde_json::json!({"pr": pr, "head": head, "target": target, "run": run.0, "tests": tests}),
    }).map_err(|error| EffectsError::Ci(error.to_string()))
}

fn ranked_hold_resolved(
    snapshot: &coalesce_engine::EngineSnapshot,
    pr: PullRequestId,
    journal: &[JournalLine],
) -> bool {
    let Some(row) = snapshot
        .batches
        .iter()
        .rev()
        .find(|row| row.pull_requests.contains(&pr))
    else {
        return false;
    };
    if !matches!(&row.status, coalesce_engine::BatchStatus::Failed { reason }
        if reason.starts_with("Passing isolated CI did not resolve a ranked failure"))
    {
        return false;
    }
    let Some((index, context)) = journal.iter().enumerate().rev().find(|(_, line)| {
        line.kind == "ranked_flake_hold"
            && line.detail["batch"].as_u64() == Some(u64::from(row.id.0))
    }) else {
        // Older rank-only holds lacked proof; let their PRs return to normal CI.
        return true;
    };
    if context.detail["target"].as_str() != Some(&snapshot.target_head_revision.0) {
        return true;
    }
    let Some(tests) = context.detail["tests"].as_array() else {
        return false;
    };
    let overlaps = |names: &[String]| {
        tests
            .iter()
            .filter_map(|test| test.as_str())
            .any(|test| names.iter().any(|name| name == test))
    };
    let later_hold = journal[index + 1..].iter().any(|line| {
        line.kind == "ranked_flake_hold"
            && line.detail["target"] == context.detail["target"]
            && line.detail["pr"].as_u64().is_some_and(|other| {
                other != pr.0 && snapshot.flake_held.contains(&PullRequestId(other))
            })
            && serde_json::from_value::<Vec<String>>(line.detail["tests"].clone())
                .is_ok_and(|names| overlaps(&names))
    });
    later_hold
        || snapshot.queue.iter().any(|item| {
            if item.pr == pr
                || !matches!(&item.status, coalesce_engine::QueueItemStatus::Evicted { reason }
            if reason.starts_with("tip validation:"))
            {
                return false;
            }
            snapshot
                .batches
                .iter()
                .rev()
                .find(|row| row.pull_requests == [item.pr])
                .and_then(|row| flake_confirmation_tests(journal, row.id))
                .is_some_and(|names| overlaps(&names))
        })
}

pub(crate) async fn isolated_pass_hold(
    store: &StateStore,
    github: &GitHubConnector,
    engine: &Engine,
    opts: &RunOptions<'_>,
    batch: BatchId,
) -> Result<Option<EngineEvent>, EffectsError> {
    let Some(pr) = isolated_pr(engine, batch) else {
        return Ok(None);
    };
    let Some(head) = batch_pr_heads_from_journal(store, batch)?.remove(&pr) else {
        return Ok(None);
    };
    let journal = store
        .read_journal()
        .map_err(|error| EffectsError::Ci(error.to_string()))?;
    let target = &engine.snapshot().target_head_revision;
    let tests = proven_ranked_isolated_failures(&journal, pr, &head, target);
    if tests.is_empty() {
        return Ok(None);
    }
    store.append_journal(&JournalLine {
        kind: "ranked_flake_hold".into(),
        detail: serde_json::json!({"batch": batch.0, "pr": pr, "target": target, "tests": tests}),
    }).map_err(|error| EffectsError::Ci(error.to_string()))?;
    comment_on_flake(store, github, opts, pr, &tests, &journal).await?;
    Ok(Some(EngineEvent::BatchFlakeHeld {
        batch,
        reason: format!(
            "Passing isolated CI did not resolve a ranked failure: {}",
            tests.join(", ")
        ),
    }))
}

async fn hold_inconclusive_ci(
    store: &StateStore,
    github: &GitHubConnector,
    opts: &RunOptions<'_>,
    batch: BatchId,
    pr: u64,
    reason: &str,
    jobs: &[String],
) -> Result<Vec<EngineEvent>, EffectsError> {
    let head = batch_pr_heads_from_journal(store, batch)?.remove(&pr);
    let jobs: Vec<_> = jobs
        .iter()
        .take(5)
        .map(|job| {
            job.replace('`', "'")
                .replace(char::is_control, " ")
                .chars()
                .take(120)
                .collect::<String>()
        })
        .collect();
    let details = if jobs.is_empty() {
        String::new()
    } else {
        format!(
            " Failing CI jobs were {}.",
            jobs.iter()
                .map(|job| format!("`{job}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let message = format!("Held after inconclusive isolated CI. {reason}.{details} A new commit can retry validation.");
    let journal = store
        .read_journal()
        .map_err(|error| EffectsError::Ci(error.to_string()))?;
    if !journal.iter().any(|line| {
        line.kind == "inconclusive_ci_hold_notice"
            && line.detail["pr"].as_u64() == Some(pr)
            && head.as_ref().map_or_else(
                || line.detail["batch"].as_u64() == Some(u64::from(batch.0)),
                |head| line.detail["head"].as_str() == Some(head.0.as_str()),
            )
    }) {
        store.append_journal(&JournalLine {
            kind: "inconclusive_ci_hold_notice".into(),
            detail: serde_json::json!({ "batch": batch.0, "pr": pr, "head": head, "jobs": jobs, "reason": reason }),
        }).map_err(|error| EffectsError::Ci(error.to_string()))?;
        if opts.write_mode.writes_github_outcomes() {
            if let Err(error) = github.queue_message(PullRequestId(pr), &message).await {
                tracing::warn!(pr, %error, "could not confirm isolated CI hold comment");
            }
        }
    }
    Ok(vec![EngineEvent::BatchFlakeHeld {
        batch,
        reason: message,
    }])
}

pub(crate) fn flake_retry_pending(journal: &[JournalLine], batch: BatchId) -> bool {
    let Some(attempt) = journal
        .iter()
        .rev()
        .find(|line| {
            line.kind == "ci_retry_started"
                && line.detail["batch"].as_u64() == Some(u64::from(batch.0))
        })
        .map(|line| line.detail["attempt"].as_u64().unwrap_or(1))
    else {
        return false;
    };
    journal
        .iter()
        .rev()
        .find(|line| {
            matches!(
                line.kind.as_str(),
                "ci_retry_started" | "ci_retry_passed" | "ci_retry_failed" | "ci_retry_cancelled"
            ) && line.detail["batch"].as_u64() == Some(u64::from(batch.0))
                && line.detail["attempt"].as_u64().unwrap_or(1) == attempt
        })
        .is_some_and(|line| line.kind == "ci_retry_started")
}

/// One same-tree CI redispatch after failure (checklist B8).
#[allow(clippy::too_many_arguments)]
async fn maybe_redispatch_for_flake(
    store: &StateStore,
    ci: &HostCi<'_>,
    batch: coalesce_engine::BatchId,
    revision: Revision,
    retry_allowed: bool,
    attempt: u64,
    run: CiRunId,
    observed: coalesce_connectors::ObservedCiFailure,
    log_text: String,
) -> Result<Option<(coalesce_connectors::ObservedCiFailure, String, CiRunId)>, EffectsError> {
    if !retry_allowed {
        return Ok(Some((observed, log_text, run)));
    }
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    let retry_run = if let Some(existing) = journal.iter().rev().find_map(|line| {
        (line.kind == "ci_retry_started"
            && line.detail["batch"].as_u64() == Some(u64::from(batch.0))
            && line.detail["attempt"].as_u64().unwrap_or(1) == attempt
            && line.detail["revision"]
                .as_str()
                .is_none_or(|sha| sha == revision.0))
        .then(|| line.detail["run"].as_str())
        .flatten()
    }) {
        CiRunId(existing.into())
    } else {
        let retry_run = ci.trigger_batch(batch, revision.clone()).await?;
        store
            .append_journal(&JournalLine {
                kind: "ci_retry_started".into(),
                detail: serde_json::json!({ "batch": batch.0, "run": retry_run.0, "revision": revision.0, "attempt": attempt }),
            })
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        retry_run
    };

    if retry_run == run
        || journal.iter().any(|line| {
            line.kind == "ci_retry_started"
                && line.detail["batch"].as_u64() == Some(u64::from(batch.0))
                && line.detail["attempt"].as_u64().unwrap_or(1) != attempt
                && line.detail["run"].as_str() == Some(&retry_run.0)
        })
    {
        return Ok(Some((observed, log_text, run)));
    }

    match ci.poll_target_until_complete(&retry_run).await? {
        coalesce_effects::CiStatus::Passed => {
            store
                .append_journal(&JournalLine {
                    kind: "ci_retry_passed".into(),
                    detail: serde_json::json!({ "batch": batch.0, "attempt": attempt }),
                })
                .map_err(|e| EffectsError::Ci(e.to_string()))?;
            Ok(Some((observed_with_retry_pass(observed), log_text, run)))
        }
        coalesce_effects::CiStatus::Failed { .. } => {
            store
                .append_journal(&JournalLine {
                    kind: "ci_retry_failed".into(),
                    detail: serde_json::json!({ "batch": batch.0, "attempt": attempt }),
                })
                .map_err(|e| EffectsError::Ci(e.to_string()))?;
            let (retry_observed, retry_log) = ci_observed_failure(ci, &retry_run).await?;
            Ok(Some((retry_observed, retry_log, retry_run)))
        }
        CiStatus::Transient { reason } => {
            store.append_journal(&JournalLine {
                kind: "ci_poll_deferred".into(),
                detail: serde_json::json!({ "batch": batch.0, "run": retry_run.0, "reason": reason }),
            }).map_err(|e| EffectsError::Ci(e.to_string()))?;
            Ok(None)
        }
        CiStatus::Cancelled { .. } => {
            store
                .append_journal(&JournalLine {
                    kind: "ci_retry_cancelled".into(),
                    detail: serde_json::json!({ "batch": batch.0, "attempt": attempt }),
                })
                .map_err(|e| EffectsError::Ci(e.to_string()))?;
            Ok(Some((observed, log_text, run)))
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn maybe_analyze_depot_failure(
    store: &StateStore,
    github: &GitHubConnector,
    engine: &Engine,
    _run: &CiRunId,
    batch: coalesce_engine::BatchId,
    reason: &str,
    observed: &coalesce_connectors::ObservedCiFailure,
    opts: &RunOptions<'_>,
) -> Result<Option<crate::failure_pipeline::FailurePipelineResult>, CommandExecError> {
    let tip_failed = tip_failed_tests_from_store(store);
    if let Some(workspace) = opts.failure_workspace {
        let mut case = blame_case_for_batch(
            github,
            engine.snapshot(),
            batch,
            observed,
            &tip_failed,
            Some(workspace),
        )
        .await?;
        apply_journal_evidence(store, engine, &mut case)?;
        let pipeline = run_failure_pipeline_on_case(workspace, case)?;
        journal_failure_pipeline(store, batch, &pipeline, reason)?;
        return Ok(Some(pipeline));
    }
    if let Some(fixture) = opts.failure_fixture {
        let pipeline = run_failure_pipeline(fixture)?;
        journal_failure_pipeline(store, batch, &pipeline, reason)?;
        return Ok(Some(pipeline));
    }
    Ok(None)
}

/// Fill solo-on-tip runs and the target result from journaled runs on the current target tip.
fn apply_journal_evidence(
    store: &StateStore,
    engine: &Engine,
    case: &mut coalesce_blame::BatchBlameCase,
) -> Result<(), CommandExecError> {
    let journal = store.read_journal()?;
    let tip = &engine.snapshot().target_head_revision.0;
    let evidence = evidence_from_journal(&journal, &case.arming_order, tip);
    apply_evidence(&evidence, &mut case.observed);
    Ok(())
}

/// A batch of one PR with no speculative base, tested on the target tip, is that PR alone.
pub(crate) fn isolated_pr(engine: &Engine, batch: BatchId) -> Option<u64> {
    let row = engine.snapshot().batches.iter().find(|b| b.id == batch)?;
    (row.pull_requests.len() == 1 && row.speculative_base.is_empty())
        .then(|| row.pull_requests[0].0)
}

fn journal_isolating_run(
    store: &StateStore,
    engine: &Engine,
    batch: BatchId,
    result: Option<RunResult>,
) -> Result<bool, EffectsError> {
    let (Some(pr), Some(result)) = (isolated_pr(engine, batch), result) else {
        return Ok(false);
    };
    let snapshot = engine.snapshot();
    let tested_base = snapshot
        .batches
        .iter()
        .find(|row| row.id == batch)
        .and_then(|row| row.tested_base_revision.as_ref())
        .unwrap_or(&snapshot.target_head_revision);
    store
        .append_journal(&isolating_run_line(pr, &tested_base.0, &result))
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    Ok(true)
}

/// After a new isolating or target run, decide again every failed batch still deferred.
/// Only a changed decision is journaled; the run loop applies it.
async fn redecide_deferred_batches(
    store: &StateStore,
    github: &GitHubConnector,
    engine: &Engine,
    opts: &RunOptions<'_>,
) -> Result<(), CommandExecError> {
    let Some(workspace) = opts.failure_workspace else {
        return Ok(());
    };
    let journal = store.read_journal()?;
    let tip_failed = tip_failed_tests_from_store(store);
    for (batch, observed) in deferred_failed_batches(&journal) {
        if !engine.snapshot().batches.iter().any(|b| b.id == batch) {
            continue;
        }
        let mut case = blame_case_for_batch(
            github,
            engine.snapshot(),
            batch,
            &observed,
            &tip_failed,
            Some(workspace),
        )
        .await?;
        apply_journal_evidence(store, engine, &mut case)?;
        let pipeline = run_failure_pipeline_on_case(workspace, case)?;
        let d = &pipeline.decision;
        // Only isolating evidence changes a decision here; a retry is never re-issued.
        if !d.reject.is_empty() || !d.land.is_empty() {
            journal_failure_pipeline(store, batch, &pipeline, "isolating run recorded")?;
        }
    }
    Ok(())
}

/// Run `RunCi` through Depot so we can journal the run id for log/blame follow-up.
#[allow(clippy::too_many_arguments)]
#[derive(serde::Deserialize, serde::Serialize)]
struct ScopedProbe {
    revision: Revision,
    checks: Vec<String>,
}

fn verified_scoped_probe(log: &str, probe: &ScopedProbe) -> bool {
    let mut receipts = log.lines().filter_map(|line| {
        line.split_once("COALESCE_CHECKS ")
            .map(|(_, receipt)| receipt)
    });
    let Some(receipt) = receipts
        .next()
        .and_then(|text| serde_json::from_str::<ScopedProbe>(text).ok())
    else {
        return false;
    };
    receipts.next().is_none()
        && receipt.revision == probe.revision
        && receipt.checks == probe.checks
}

fn is_ci_definition(path: &std::path::Path) -> bool {
    [
        ".github",
        ".depot",
        ".ci",
        "ci",
        ".circleci",
        "Jenkinsfile",
        ".gitlab-ci.yml",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
}

async fn scoped_probe_checks(
    store: &StateStore,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    engine: &Engine,
    batch: BatchId,
) -> Option<Vec<String>> {
    let config = github.config().scoped_ci.as_ref()?;
    if config.workflow.trim().is_empty() {
        return None;
    }
    let snapshot = engine.snapshot();
    let probe = snapshot
        .batches
        .iter()
        .find(|row| row.id == batch && row.is_bisect_probe)?;
    let session = snapshot.bisect.session.as_ref()?;
    let origin = snapshot.batches.iter().rev().find(|row| {
        row.id.0 < batch.0
            && !row.is_bisect_probe
            && matches!(row.status, coalesce_engine::BatchStatus::Failed { .. })
            && row.tested_base_revision.is_some()
            && row.tested_base_revision == probe.tested_base_revision
            && row.pull_requests.len() == session.original_prs.len()
            && row
                .pull_requests
                .iter()
                .all(|pr| session.original_prs.contains(pr))
    })?;
    let failed_run = latest_ci_run_for_batch(store, origin.id).ok()??;
    let checks = ci.failed_check_keys(&failed_run).await.ok()?;
    if checks.is_empty()
        || checks
            .iter()
            .any(|key| key.is_empty() || !config.independent_checks.contains(key))
    {
        return None;
    }
    let heads = batch_pr_heads_from_journal(store, origin.id).ok()?;
    for pr in origin
        .queue_scope_prs()
        .into_iter()
        .chain(probe.queue_scope_prs())
        .collect::<std::collections::BTreeSet<_>>()
    {
        let head = heads.get(&pr.0)?;
        if github.pull_head_sha(pr).await.ok().as_ref() != Some(head)
            || github
                .scoped_ci_change_paths(pr)
                .await
                .ok()?
                .iter()
                .any(|path| {
                    is_ci_definition(path)
                        || config
                            .ci_paths
                            .iter()
                            .any(|prefix| path.starts_with(prefix))
                })
        {
            return None;
        }
    }
    Some(checks)
}

enum ScopedRun {
    Unavailable,
    Pending,
    Passed,
    Failed(CiRunId),
}

/// A scoped result can advance a diagnostic probe. The ordinary integration batch still
/// needs full CI before landing.
async fn scoped_probe_run(
    store: &StateStore,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    engine: &Engine,
    batch: BatchId,
    revision: &Revision,
) -> Result<ScopedRun, EffectsError> {
    let Some(config) = github.config().scoped_ci.as_ref() else {
        return Ok(ScopedRun::Unavailable);
    };
    let journal = store
        .read_journal()
        .map_err(|error| EffectsError::Ci(error.to_string()))?;
    let for_batch = |line: &&JournalLine| line.detail["batch"].as_u64() == Some(u64::from(batch.0));
    if journal
        .iter()
        .filter(for_batch)
        .any(|line| line.kind == "scoped_probe_fallback")
    {
        return Ok(ScopedRun::Unavailable);
    }
    let (probe, run) = if let Some(line) = journal
        .iter()
        .rev()
        .filter(for_batch)
        .find(|line| line.kind == "scoped_probe_started")
    {
        let probe = serde_json::from_value::<ScopedProbe>(line.detail["probe"].clone())
            .map_err(|error| EffectsError::Ci(error.to_string()))?;
        let run = CiRunId(line.detail["run"].as_str().unwrap_or_default().to_owned());
        (probe, run)
    } else {
        let Some(checks) = scoped_probe_checks(store, github, ci, engine, batch).await else {
            return Ok(ScopedRun::Unavailable);
        };
        let probe = ScopedProbe {
            revision: revision.clone(),
            checks,
        };
        let encoded = serde_json::to_string(&probe.checks)
            .map_err(|error| EffectsError::Ci(error.to_string()))?;
        let Ok(run) = ci
            .trigger_scoped_probe(batch, revision, &config.workflow, &encoded)
            .await
        else {
            return Ok(ScopedRun::Unavailable);
        };
        store
            .append_journal(&JournalLine {
                kind: "scoped_probe_started".into(),
                detail: serde_json::json!({"batch": batch.0, "probe": probe, "run": run.0}),
            })
            .map_err(|error| EffectsError::Ci(error.to_string()))?;
        (probe, run)
    };
    if &probe.revision == revision {
        match ci.poll_until_complete(&run).await {
            Ok(CiStatus::Transient { .. }) => return Ok(ScopedRun::Pending),
            Ok(CiStatus::Passed) => {
                if let Some(key) = config.receipt_job.as_deref() {
                    if ci
                        .scoped_receipt_log(&run, key)
                        .await
                        .is_ok_and(|log| verified_scoped_probe(&log, &probe))
                    {
                        return Ok(ScopedRun::Passed);
                    }
                }
            }
            Ok(CiStatus::Failed { .. }) => {
                if let Ok(log) = ci.fetch_run_log(&run).await {
                    if verified_scoped_probe(&log.text, &probe)
                        && !named_batch_tests(&log.text).is_empty()
                    {
                        return Ok(ScopedRun::Failed(run));
                    }
                }
            }
            _ => {}
        }
    }
    store
        .append_journal(&JournalLine {
            kind: "scoped_probe_fallback".into(),
            detail: serde_json::json!({"batch": batch.0, "run": run.0}),
        })
        .map_err(|error| EffectsError::Ci(error.to_string()))?;
    Ok(ScopedRun::Unavailable)
}

async fn dispatch_run_ci(
    store: &StateStore,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    engine: &Engine,
    batch: coalesce_engine::BatchId,
    revision: coalesce_engine::Revision,
    opts: &RunOptions<'_>,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let drift = batch_pr_head_drift_events(store, github, batch).await?;
    if !drift.is_empty() {
        return Ok(drift);
    }
    let run = if let Some(existing) = latest_ci_run_for_batch(store, batch)? {
        existing
    } else {
        let dispatched = match scoped_probe_run(store, github, ci, engine, batch, &revision).await?
        {
            ScopedRun::Pending => return Ok(vec![]),
            ScopedRun::Passed => {
                if let Some(hold) = isolated_pass_hold(store, github, engine, opts, batch).await? {
                    return Ok(vec![hold]);
                }
                return Ok(vec![EngineEvent::BatchCiPassed { batch }]);
            }
            ScopedRun::Failed(run) => Ok(run),
            ScopedRun::Unavailable => ci.trigger_batch(batch, revision.clone()).await,
        };
        let run = match dispatched {
            Ok(run) => run,
            Err(e) => {
                if let Some(reason) = dispatch_error_deferrable(&e) {
                    store
                        .append_journal(&JournalLine {
                            kind: "ci_poll_deferred".into(),
                            detail: serde_json::json!({
                                "batch": batch.0,
                                "reason": reason,
                            }),
                        })
                        .map_err(|e| EffectsError::Ci(e.to_string()))?;
                    return Ok(vec![]);
                }
                return Err(e);
            }
        };
        store
            .append_journal(&JournalLine {
                kind: "ci_run_started".into(),
                detail: serde_json::json!({ "batch": batch.0, "run": run.0 }),
            })
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        run
    };

    let status = match ci.poll_until_complete(&run).await {
        Ok(s) => s,
        Err(e) => {
            if let Some(reason) = dispatch_error_deferrable(&e) {
                store
                    .append_journal(&JournalLine {
                        kind: "ci_poll_deferred".into(),
                        detail: serde_json::json!({
                            "batch": batch.0,
                            "run": run.0,
                            "reason": reason,
                        }),
                    })
                    .map_err(|e| EffectsError::Ci(e.to_string()))?;
                return Ok(vec![]);
            }
            return Err(e);
        }
    };
    let tip_failed = tip_failed_tests_from_store(store);
    let (mut events, observed, log_text, active_run) = match status {
        coalesce_effects::CiStatus::Passed => {
            if let Some(hold) = isolated_pass_hold(store, github, engine, opts, batch).await? {
                return Ok(vec![hold]);
            }
            journal_isolating_run(store, engine, batch, Some(RunResult::Passed))?;
            (
                vec![EngineEvent::BatchCiPassed { batch }],
                None,
                String::new(),
                run,
            )
        }
        coalesce_effects::CiStatus::Failed { reason } => {
            let first_batch_failure =
                engine.snapshot().batches.iter().any(|row| {
                    row.id == batch && !row.is_bisect_probe && row.pull_requests.len() > 1
                });
            if first_batch_failure {
                let tip = &engine.snapshot().target_head_revision;
                let journal = store
                    .read_journal()
                    .map_err(|e| EffectsError::Ci(e.to_string()))?;
                match last_target_health(&journal, &tip.0) {
                    Some(true) => {}
                    Some(false) => {
                        return Ok(vec![EngineEvent::TargetHealthChecked {
                            revision: tip.clone(),
                            passed: false,
                        }])
                    }
                    None => {
                        store
                            .append_journal(&JournalLine {
                                kind: "ci_poll_deferred".into(),
                                detail: serde_json::json!({
                                    "batch": batch.0,
                                    "run": run.0,
                                    "waiting_for_target_health": tip.0,
                                }),
                            })
                            .map_err(|e| EffectsError::Ci(e.to_string()))?;
                        return start_target_health_check(store, ci, tip, false).await;
                    }
                }
            }
            let (observed, log_text) = ci_observed_failure(ci, &run).await?;
            let tests = named_batch_tests(&log_text);
            let first_failed_jobs = observed.failed_jobs.clone();
            let heads = batch_pr_heads_from_journal(store, batch)?;
            let journal = store
                .read_journal()
                .map_err(|e| EffectsError::Ci(e.to_string()))?;
            journal_ranked_solo_failure(store, engine, batch, &run, &heads, &tests, &journal)?;
            let recurring = recurring_flake(&journal, batch, &heads, &tests);
            if recurring {
                if let Some(pr) = isolated_pr(engine, batch) {
                    comment_on_flake(store, github, opts, pr, &tests, &journal).await?;
                    return Ok(vec![EngineEvent::BatchFlakeHeld {
                        batch,
                        reason: format!("intermittent CI failure repeated: {}", tests.join(", ")),
                    }]);
                }
            }
            let solo = isolated_pr(engine, batch);
            let retry_allowed = solo.is_some() || (opts.flake_redispatch && !recurring);
            let Some((mut observed, mut log_text, mut active_run)) = maybe_redispatch_for_flake(
                store,
                ci,
                batch,
                revision.clone(),
                retry_allowed,
                1,
                run.clone(),
                observed,
                log_text,
            )
            .await?
            else {
                return Ok(vec![]);
            };
            if observed.deterministic == Some(false) {
                journal_failure_observed(store, batch, &active_run, &observed)?;
                // Keep the first failed-then-passed observation even if verification fails.
                store
                    .append_journal(&JournalLine {
                        kind: "flake_rerun_passed".into(),
                        detail: serde_json::json!({ "batch": batch.0, "run": active_run.0, "heads": heads, "tests": tests }),
                    })
                    .map_err(|e| EffectsError::Ci(e.to_string()))?;
                if let Some(pr) = solo {
                    comment_on_flake(store, github, opts, pr, &tests, &journal).await?;
                    observed.deterministic = Some(true);
                    let Some((confirmation, _, _)) = maybe_redispatch_for_flake(
                        store,
                        ci,
                        batch,
                        revision.clone(),
                        true,
                        2,
                        active_run,
                        observed,
                        log_text,
                    )
                    .await?
                    else {
                        return Ok(vec![]);
                    };
                    if confirmation.deterministic != Some(false) {
                        return Ok(vec![EngineEvent::BatchFlakeHeld {
                            batch,
                            reason: "two distinct same-tree reruns did not pass".into(),
                        }]);
                    }
                } else if !tests.is_empty() {
                    let mut failure = EngineEvent::BatchCiFailed {
                        batch,
                        reason: format!(
                            "intermittent CI failure in shared batch: {}",
                            tests.join(", ")
                        ),
                        kind: coalesce_engine::CiFailureKind::Unknown,
                        culprit_belief: None,
                        failure_evidence: None,
                    };
                    if let Some(workspace) = opts.failure_workspace {
                        if let Ok(Some(bundle)) = attribution_bundle_for_batch(
                            github,
                            engine.snapshot(),
                            batch,
                            &observed,
                            &tip_failed,
                            &log_text,
                            workspace,
                        )
                        .await
                        {
                            failure = merge_attribution_into_failed(failure, &bundle);
                            journal_failure_attribution(store, batch, &bundle)?;
                        }
                    }
                    return Ok(vec![failure]);
                }
                if let Some(hold) = isolated_pass_hold(store, github, engine, opts, batch).await? {
                    return Ok(vec![hold]);
                }
                journal_isolating_run(store, engine, batch, Some(RunResult::Passed))?;
                return Ok(vec![EngineEvent::BatchCiPassed { batch }]);
            }
            if let Some(pr) = solo {
                let retry_tests = if active_run != run {
                    named_batch_tests(&log_text)
                } else {
                    vec![]
                };
                let repeated = repeated_test_failures(&tests, &retry_tests);
                if repeated.is_empty() {
                    let mut unconfirmed = tests;
                    unconfirmed.extend(retry_tests);
                    if unconfirmed.is_empty() {
                        let jobs: Vec<_> = first_failed_jobs
                            .iter()
                            .filter(|job| active_run != run && observed.failed_jobs.contains(job))
                            .cloned()
                            .collect();
                        let reason = if jobs.is_empty() {
                            "Neither attempt identified a repeatable test failure"
                        } else {
                            "The same jobs failed on both attempts without a named test"
                        };
                        return hold_inconclusive_ci(store, github, opts, batch, pr, reason, &jobs)
                            .await;
                    }
                    unconfirmed.sort();
                    unconfirmed.dedup();
                    comment_on_flake(store, github, opts, pr, &unconfirmed, &journal).await?;
                    return Ok(vec![EngineEvent::BatchFlakeHeld {
                        batch,
                        reason: "two isolated CI runs did not confirm the same named failure"
                            .into(),
                    }]);
                }
                // A test can flake on consecutive runs. Confirm once more before asking the
                // target to distinguish an isolated break from an intermittent test.
                let Some((confirmation, confirmation_log, confirmation_run)) =
                    maybe_redispatch_for_flake(
                        store,
                        ci,
                        batch,
                        revision.clone(),
                        true,
                        2,
                        run.clone(),
                        observed,
                        log_text,
                    )
                    .await?
                else {
                    return Ok(vec![]);
                };
                let confirmed = if confirmation_run == run
                    || confirmation_run == active_run
                    || confirmation.deterministic == Some(false)
                {
                    vec![]
                } else {
                    repeated_test_failures(&repeated, &named_batch_tests(&confirmation_log))
                };
                if confirmed.is_empty() {
                    if confirmation.deterministic == Some(false) {
                        store.append_journal(&JournalLine {
                            kind: "flake_rerun_passed".into(),
                            detail: serde_json::json!({ "batch": batch.0, "run": active_run.0, "heads": heads, "tests": repeated }),
                        }).map_err(|e| EffectsError::Ci(e.to_string()))?;
                    }
                    comment_on_flake(store, github, opts, pr, &repeated, &journal).await?;
                    return Ok(vec![EngineEvent::BatchFlakeHeld {
                        batch,
                        reason:
                            "a third isolated run did not reproduce the same named test failure"
                                .into(),
                    }]);
                }
                observed = confirmation;
                log_text = confirmation_log;
                active_run = confirmation_run;
                observed.batch_failed.clone_from(&confirmed);
                if let Some(files) = order_receipt(&log_text, &revision)
                    .and_then(|files| order_prefix(files, &confirmed))
                {
                    store
                        .append_journal(&JournalLine {
                            kind: "isolated_test_order".into(),
                            detail: serde_json::json!({ "batch": batch.0, "files": files }),
                        })
                        .map_err(|e| EffectsError::Ci(e.to_string()))?;
                }
                store
                    .append_journal(&JournalLine {
                        kind: "flake_target_confirmation_required".into(),
                        detail: serde_json::json!({ "batch": batch.0, "tests": confirmed, "solo_failures": 3 }),
                    })
                    .map_err(|e| EffectsError::Ci(e.to_string()))?;
            }
            journal_failure_observed(store, batch, &active_run, &observed)?;
            journal_isolating_run(
                store,
                engine,
                batch,
                RunResult::from_failed_tests(false, &observed.batch_failed),
            )?;
            use coalesce_connectors::TipCheckOutcome;
            if matches!(
                github
                    .tip_check_outcome(&engine.snapshot().target_head_revision)
                    .await,
                Ok(TipCheckOutcome::Pending)
            ) {
                store
                    .append_journal(&JournalLine {
                        kind: "ci_poll_deferred".into(),
                        detail: serde_json::json!({
                            "batch": batch.0,
                            "run": run.0,
                            "reason": "target branch checks still running",
                        }),
                    })
                    .map_err(|e| EffectsError::Ci(e.to_string()))?;
                return Ok(vec![]);
            }
            let mut kind = if observed.deterministic == Some(false) {
                coalesce_engine::CiFailureKind::Transient
            } else {
                coalesce_engine::CiFailureKind::Unknown
            };
            if !tip_failed.is_empty()
                && observed
                    .batch_failed
                    .iter()
                    .any(|f| tip_failed.iter().any(|t| pytest_node_ids_match(f, t)))
            {
                kind = coalesce_engine::CiFailureKind::BrokenBase;
            }
            (
                vec![EngineEvent::BatchCiFailed {
                    batch,
                    reason: reason.clone(),
                    kind,
                    culprit_belief: None,
                    failure_evidence: None,
                }],
                Some(observed),
                log_text,
                active_run,
            )
        }
        coalesce_effects::CiStatus::Cancelled { reason } => {
            if let Some(pr) = isolated_pr(engine, batch) {
                let Some((retry, _, _)) = maybe_redispatch_for_flake(
                    store,
                    ci,
                    batch,
                    revision.clone(),
                    true,
                    1,
                    run,
                    coalesce_connectors::ObservedCiFailure::default(),
                    String::new(),
                )
                .await?
                else {
                    return Ok(vec![]);
                };
                if retry.deterministic == Some(false) {
                    if let Some(hold) =
                        isolated_pass_hold(store, github, engine, opts, batch).await?
                    {
                        return Ok(vec![hold]);
                    }
                    journal_isolating_run(store, engine, batch, Some(RunResult::Passed))?;
                    return Ok(vec![EngineEvent::BatchCiPassed { batch }]);
                }
                return hold_inconclusive_ci(
                    store,
                    github,
                    opts,
                    batch,
                    pr,
                    "The initial run was cancelled and its rerun did not pass",
                    &retry.failed_jobs,
                )
                .await;
            }
            let (observed, log_text) = ci_observed_failure(ci, &run).await?;
            journal_failure_observed(store, batch, &run, &observed)?;
            (
                vec![EngineEvent::BatchCiFailed {
                    batch,
                    reason: reason.clone(),
                    kind: coalesce_engine::CiFailureKind::Unknown,
                    culprit_belief: None,
                    failure_evidence: None,
                }],
                Some(observed),
                log_text,
                run,
            )
        }
        coalesce_effects::CiStatus::Transient { reason } => {
            store
                .append_journal(&JournalLine {
                    kind: "ci_poll_deferred".into(),
                    detail: serde_json::json!({
                        "batch": batch.0,
                        "run": run.0,
                        "reason": reason,
                    }),
                })
                .map_err(|e| EffectsError::Ci(e.to_string()))?;
            return Ok(vec![]);
        }
    };

    if let Some(observed) = observed.as_ref() {
        if let Some(workspace) = opts.failure_workspace {
            if let Ok(Some(bundle)) = attribution_bundle_for_batch(
                github,
                engine.snapshot(),
                batch,
                observed,
                &tip_failed,
                &log_text,
                workspace,
            )
            .await
            {
                events[0] = merge_attribution_into_failed(events[0].clone(), &bundle);
                journal_failure_attribution(store, batch, &bundle)?;
            }
        }
        if opts.failure_workspace.is_some() || opts.failure_fixture.is_some() {
            let reason = match &events[0] {
                EngineEvent::BatchCiFailed { reason, .. } => reason.as_str(),
                _ => "ci failed",
            };
            let _ = maybe_analyze_depot_failure(
                store,
                github,
                engine,
                &active_run,
                batch,
                reason,
                observed,
                opts,
            )
            .await
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        }
    }

    if isolated_pr(engine, batch).is_some() {
        redecide_deferred_batches(store, github, engine, opts)
            .await
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
    }
    Ok(events)
}

async fn dispatch_run_tip_checks(
    store: &StateStore,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    engine: &Engine,
    opts: &RunOptions<'_>,
    batch: coalesce_engine::BatchId,
    base_revision: Revision,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    if let Some(original_base) = engine
        .snapshot()
        .batches
        .iter()
        .find(|row| row.id == batch)
        .and_then(|row| row.tested_base_revision.as_ref())
        .filter(|base| *base != &base_revision)
    {
        let recorded_pass = journal
            .iter()
            .rev()
            .find(|line| {
                line.kind == crate::isolation_evidence::TARGET_RUN
                    && line.detail["target_revision"].as_str() == Some(&original_base.0)
            })
            .and_then(|line| line.detail["passed"].as_bool());
        if last_target_health(&journal, &original_base.0).or(recorded_pass) != Some(true) {
            // The isolated failure belongs to an older base whose health is unknown.
            // Re-enter normal CI after the current target is verified, preserving the
            // recorded attempts without blaming the PR on an incomparable base.
            return Ok(vec![EngineEvent::TipValidationUnknown {
                batch,
                reason: "The original target revision was not verified healthy; retry after target CI passes".into(),
            }]);
        }
    }
    let pending = pending_tip_runs(&journal);
    if pending
        .iter()
        .any(|run| run.batch == Some(batch.0) && run.revision == base_revision.0)
    {
        return Ok(vec![]);
    }
    if let Some(shared) = pending
        .iter()
        .find(|run| run.revision == base_revision.0 && run.ordered_files.is_none())
    {
        store
            .append_journal(&JournalLine {
                kind: "tip_run_joined".into(),
                detail: serde_json::json!({
                    "batch": batch.0,
                    "run": shared.run,
                    "revision": shared.revision,
                    "started_at": shared.started_at,
                }),
            })
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        return Ok(vec![]);
    }

    if opts.write_mode.writes_github_outcomes() {
        let live = github.target_branch_tip().await?;
        if live != base_revision {
            let mut events = Vec::new();
            if engine.snapshot().target_head_revision != live {
                events.push(EngineEvent::TargetBranchAdvanced {
                    revision: live,
                    force: false,
                });
            }
            events.push(EngineEvent::TipValidationStale { batch });
            return Ok(events);
        }
    }
    let pending = start_tip_run(store, ci, batch, base_revision).await?;
    let poll = poll_tip_status(store, ci, &pending, target_run_limit(opts)).await?;
    apply_tip_poll(store, github, ci, engine, opts, &pending, poll).await
}

async fn start_tip_run(
    store: &StateStore,
    ci: &HostCi<'_>,
    batch: BatchId,
    base_revision: Revision,
) -> Result<PendingTipRun, EffectsError> {
    store
        .append_journal(&JournalLine {
            kind: "tip_validation_started".into(),
            detail: serde_json::json!({ "batch": batch.0, "revision": base_revision.0 }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;

    let run = ci.trigger_tip_check(base_revision.clone()).await?;
    let started_at = unix_now();
    store
        .append_journal(&JournalLine {
            kind: TIP_RUN_STARTED.into(),
            detail: serde_json::json!({
                "batch": batch.0,
                "run": run.0,
                "revision": base_revision.0,
                "started_at": started_at,
            }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    Ok(PendingTipRun {
        batch: Some(batch.0),
        run: run.0,
        revision: base_revision.0,
        started_at,
        status_errors: 0,
        retry_at: 0,
        ordered_files: None,
    })
}

pub(crate) const TIP_RUN_STARTED: &str = "tip_run_started";
pub(crate) const DEFAULT_TARGET_RUN_LIMIT_SECS: u64 = 30 * 60;

pub(crate) async fn start_target_health_check(
    store: &StateStore,
    ci: &HostCi<'_>,
    revision: &Revision,
    scheduled: bool,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    let pending = pending_tip_runs(&journal);
    if pending
        .iter()
        .any(|run| run.batch.is_none() && run.revision == revision.0)
    {
        return Ok(vec![]);
    }
    let (run, started_at) = if let Some(shared) = pending
        .iter()
        .find(|run| run.revision == revision.0 && run.ordered_files.is_none())
    {
        (shared.run.clone(), shared.started_at)
    } else {
        match ci.trigger_tip_check(revision.clone()).await {
            Ok(run) => (run.0, unix_now()),
            Err(err) => {
                tracing::warn!(%err, "could not start target-only CI");
                store.append_journal(&JournalLine {
                    kind: TARGET_HEALTH_DISPATCH_FAILED.into(),
                    detail: serde_json::json!({ "revision": revision.0, "scheduled": scheduled }),
                }).map_err(|e| EffectsError::Ci(e.to_string()))?;
                return finish_target_health(store, revision, None);
            }
        }
    };
    store
        .append_journal(&JournalLine {
            kind: TARGET_HEALTH_STARTED.into(),
            detail: serde_json::json!({
                "revision": revision.0,
                "run": run,
                "started_at": started_at,
                "scheduled": scheduled,
            }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    Ok(vec![])
}

fn finish_target_health(
    store: &StateStore,
    revision: &Revision,
    passed: Option<bool>,
) -> Result<Vec<EngineEvent>, EffectsError> {
    store.append_journal(&JournalLine {
        kind: TARGET_HEALTH_COMPLETE.into(),
        detail: serde_json::json!({ "revision": revision.0, "passed": passed, "at": unix_now() }),
    }).map_err(|e| EffectsError::Ci(e.to_string()))?;
    if passed == Some(true) {
        store
            .append_journal(&target_run_line(&revision.0, &RunResult::Passed))
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
    }
    Ok(passed
        .map(|passed| EngineEvent::TargetHealthChecked {
            revision: revision.clone(),
            passed,
        })
        .into_iter()
        .collect())
}

fn target_run_limit(opts: &RunOptions<'_>) -> u64 {
    opts.target_run_limit_secs
        .unwrap_or(DEFAULT_TARGET_RUN_LIMIT_SECS)
}

#[derive(Clone)]
enum TipPoll {
    Pending,
    Expired,
    Complete(CiStatus),
}

async fn poll_tip_status(
    store: &StateStore,
    ci: &HostCi<'_>,
    pending: &PendingTipRun,
    limit: u64,
) -> Result<TipPoll, EffectsError> {
    let now = unix_now();
    let deadline = pending.started_at.saturating_add(limit);
    let remaining = deadline.saturating_sub(now);
    if remaining == 0 {
        return Ok(TipPoll::Expired);
    }
    if now < pending.retry_at {
        return Ok(TipPoll::Pending);
    }
    let run = CiRunId(pending.run.clone());
    let status = tokio::time::timeout(
        Duration::from_secs(remaining.min(60)),
        ci.poll_target_until_complete(&run),
    )
    .await;
    if unix_now() >= deadline {
        return Ok(TipPoll::Expired);
    }
    match status {
        Ok(Ok(status)) => Ok(TipPoll::Complete(status)),
        Err(_) => Ok(TipPoll::Pending),
        Ok(Err(error)) => {
            let errors = pending.status_errors.saturating_add(1);
            let delay = (1 << pending.status_errors.min(6)).min(60);
            store
                .append_journal(&JournalLine {
                    kind: "tip_status_retry".into(),
                    detail: serde_json::json!({
                        "run": run.0,
                        "errors": errors,
                        "retry_at": unix_now().saturating_add(delay).min(deadline),
                        "reason": error.to_string(),
                    }),
                })
                .map_err(|e| EffectsError::Ci(e.to_string()))?;
            Ok(TipPoll::Pending)
        }
    }
}

async fn apply_tip_poll(
    store: &StateStore,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    engine: &Engine,
    opts: &RunOptions<'_>,
    pending: &PendingTipRun,
    poll: TipPoll,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let Some(batch) = pending.batch.map(BatchId) else {
        let passed = match poll {
            TipPoll::Pending | TipPoll::Complete(CiStatus::Transient { .. }) => return Ok(vec![]),
            TipPoll::Complete(CiStatus::Passed) => Some(true),
            TipPoll::Complete(CiStatus::Failed { .. }) => ci
                .fetch_run_log(&CiRunId(pending.run.clone()))
                .await
                .ok()
                .filter(|log| !named_batch_tests(&log.text).is_empty())
                .map(|_| false),
            TipPoll::Expired | TipPoll::Complete(CiStatus::Cancelled { .. }) => None,
        };
        return finish_target_health(store, &Revision(pending.revision.clone()), passed);
    };
    let run = CiRunId(pending.run.clone());
    if pending.revision != engine.snapshot().target_head_revision.0 {
        if pending.ordered_files.is_none() && matches!(poll, TipPoll::Complete(CiStatus::Passed)) {
            store
                .append_journal(&target_run_line(&pending.revision, &RunResult::Passed))
                .map_err(|error| EffectsError::Ci(error.to_string()))?;
        }
        tip_validation_unknown(
            store,
            batch,
            &run,
            "target revision changed during validation",
        )?;
        return Ok(vec![EngineEvent::TipValidationStale { batch }]);
    }
    if let Some(files) = &pending.ordered_files {
        return finish_ordered_target(store, github, ci, engine, opts, pending, batch, files, poll)
            .await;
    }
    let mut events = match poll {
        TipPoll::Pending => Ok(vec![]),
        TipPoll::Expired => tip_validation_unknown(
            store,
            batch,
            &run,
            "target run did not finish within the limit",
        ),
        TipPoll::Complete(status) => {
            finish_tip_run(
                store,
                github,
                ci,
                engine,
                opts,
                batch,
                &Revision(pending.revision.clone()),
                &run,
                status,
            )
            .await
        }
    }?;
    if let [EngineEvent::TipValidationUnknown { reason, .. }] = events.as_slice() {
        let journal = store
            .read_journal()
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        if let (Some(pr), Some(tests)) = (
            isolated_pr(engine, batch),
            flake_confirmation_tests(&journal, batch),
        ) {
            comment_on_flake(store, github, opts, pr, &tests, &journal).await?;
            events = vec![EngineEvent::BatchFlakeHeld {
                batch,
                reason: reason.clone(),
            }];
        }
    }
    Ok(events)
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn tip_validation_unknown(
    store: &StateStore,
    batch: coalesce_engine::BatchId,
    run: &CiRunId,
    reason: &str,
) -> Result<Vec<EngineEvent>, EffectsError> {
    store
        .append_journal(&JournalLine {
            kind: "tip_validation_unknown".into(),
            detail: serde_json::json!({ "batch": batch.0, "run": run.0, "reason": reason }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    Ok(vec![EngineEvent::TipValidationUnknown {
        batch,
        reason: reason.into(),
    }])
}

async fn confirm_repeated_failure_on_target(
    store: &StateStore,
    ci: &HostCi<'_>,
    batch: BatchId,
    base_revision: &Revision,
    run: &CiRunId,
    result: &RunResult,
    reproduced_on_target: bool,
) -> Result<Option<Vec<EngineEvent>>, EffectsError> {
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    let belongs_to_batch =
        |line: &JournalLine| line.detail["batch"].as_u64() == Some(u64::from(batch.0));
    if reproduced_on_target || flake_confirmation_tests(&journal, batch).is_none() {
        return Ok(None);
    }
    if *result != RunResult::Passed {
        return tip_validation_unknown(
            store,
            batch,
            run,
            "repeated failure needs two passing runs of the target",
        )
        .map(Some);
    }
    let first_pass = journal.iter().find(|line| {
        line.kind == "flake_target_first_pass"
            && belongs_to_batch(line)
            && line.detail["revision"].as_str() == Some(base_revision.0.as_str())
    });
    if let Some(first) = first_pass {
        if first.detail["run"].as_str().is_some_and(|id| id != run.0) {
            return Ok(None);
        }
    } else {
        store.append_journal(&JournalLine {
            kind: "flake_target_first_pass".into(),
            detail: serde_json::json!({ "batch": batch.0, "revision": base_revision.0, "run": run.0 }),
        }).map_err(|e| EffectsError::Ci(e.to_string()))?;
    }
    if let Some(other) = pending_tip_runs(&journal).into_iter().find(|pending| {
        pending.revision == base_revision.0
            && pending.run != run.0
            && pending.ordered_files.is_none()
    }) {
        store
            .append_journal(&JournalLine {
                kind: "tip_run_joined".into(),
                detail: serde_json::json!({
                    "batch": batch.0,
                    "run": other.run,
                    "revision": other.revision,
                    "started_at": other.started_at,
                }),
            })
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
    } else if let Err(error) = start_tip_run(store, ci, batch, base_revision.clone()).await {
        tracing::warn!(%error, "could not start a second target validation run");
        return tip_validation_unknown(
            store,
            batch,
            run,
            "second target validation could not be started",
        )
        .map(Some);
    }
    Ok(Some(vec![]))
}

#[allow(clippy::too_many_arguments)]
async fn request_ordered_target(
    store: &StateStore,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    opts: &RunOptions<'_>,
    batch: BatchId,
    pr: PullRequestId,
    revision: &Revision,
    ordinary_result: &RunResult,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    let tested = batch_pr_heads_from_journal(store, batch)?
        .remove(&pr.0)
        .ok_or_else(|| EffectsError::Ci("ordered validation lacks a tested PR head".into()))?;
    let files: Option<Vec<String>> = journal
        .iter()
        .rev()
        .find(|line| {
            line.kind == "isolated_test_order"
                && line.detail["batch"].as_u64() == Some(u64::from(batch.0))
        })
        .and_then(|line| serde_json::from_value(line.detail["files"].clone()).ok());
    let workflow = ci.ordered_workflow(github).await;
    let has_receipt = files.is_some();
    if *ordinary_result == RunResult::Passed {
        if let (Some(workflow), Some(files)) = (workflow.as_deref(), files) {
            let tests = batch_failed_from_journal(store, batch)?;
            let request = serde_json::json!({ "files": files, "tests": tests }).to_string();
            match ci
                .trigger_ordered_workflow(workflow, revision.clone(), &request)
                .await
            {
                Ok(run) => {
                    store
                        .append_journal(&JournalLine {
                            kind: "ordered_tip_run_started".into(),
                            detail: serde_json::json!({
                                "batch": batch.0, "revision": revision.0, "run": run.0,
                                "started_at": unix_now(), "ordered_files": files,
                            }),
                        })
                        .map_err(|e| EffectsError::Ci(e.to_string()))?;
                    return Ok(vec![]);
                }
                Err(error) => {
                    tracing::warn!(%error, "could not dispatch ordered target validation")
                }
            }
        }
    }
    let reason = if workflow.is_none() {
        MISSING_ORDERED_WORKFLOW
    } else if !has_receipt {
        "The batch CI must print the COALESCE_TEST_ORDER_V1 order record for the tested revision (see docs/ordered-target-ci.md)"
    } else {
        "The dependency graph cleared this PR and CI could not run the target in the PR's test order"
    };
    let events = hold_for_order(
        store,
        github,
        opts.write_mode.writes_github_outcomes(),
        batch,
        pr,
        &tested,
        unix_now(),
        opts.target_recheck_secs
            .unwrap_or(DEFAULT_TARGET_RECHECK_SECS),
        reason,
    )
    .await?;
    store.append_journal(&JournalLine {
        kind: "tip_validation_unknown".into(),
        detail: serde_json::json!({ "batch": batch.0, "reason": "ordered target CI unavailable" }),
    }).map_err(|e| EffectsError::Ci(e.to_string()))?;
    Ok(events)
}

#[allow(clippy::too_many_arguments)]
async fn finish_ordered_target(
    store: &StateStore,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    engine: &Engine,
    opts: &RunOptions<'_>,
    pending: &PendingTipRun,
    batch: BatchId,
    files: &[String],
    poll: TipPoll,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let status = match poll {
        TipPoll::Pending | TipPoll::Complete(CiStatus::Transient { .. }) => return Ok(vec![]),
        TipPoll::Expired => None,
        TipPoll::Complete(status) => Some(status),
    };
    let revision = Revision(pending.revision.clone());
    let run = CiRunId(pending.run.clone());
    let Some(pr) = isolated_pr(engine, batch).map(PullRequestId) else {
        return tip_validation_unknown(
            store,
            batch,
            &run,
            "ordered target validation requires an isolated PR",
        );
    };
    let tested = batch_pr_heads_from_journal(store, batch)?.remove(&pr.0);
    let Some(tested) = tested else {
        return tip_validation_unknown(
            store,
            batch,
            &run,
            "ordered target validation lacks a tested PR head",
        );
    };
    let log = if matches!(status, Some(CiStatus::Passed | CiStatus::Failed { .. })) {
        ci.fetch_ordered_target_log(&run).await.ok()
    } else {
        None
    };
    let repeated = batch_failed_from_journal(store, batch)?;
    let matching_receipt = log
        .as_ref()
        .is_some_and(|log| verified_order(&log.text, &revision, files, &repeated));
    let current_head = github.pull_head_sha(pr).await.ok();
    let current = engine.snapshot().target_head_revision == revision
        && current_head.as_ref() == Some(&tested);
    let passed = current
        && matching_receipt
        && !repeated.is_empty()
        && matches!(status, Some(CiStatus::Passed));
    let reproduced = current
        && matching_receipt
        && matches!(status, Some(CiStatus::Failed { .. }))
        && log.as_ref().is_some_and(|log| {
            let failures = named_batch_tests(&log.text);
            repeated.iter().any(|name| {
                failures
                    .iter()
                    .any(|failure| pytest_node_ids_match(name, failure))
            })
        });
    let events = if passed {
        vec![EngineEvent::TipValidationComplete {
            batch,
            batch_failed: repeated.clone(),
            tip_failed: vec![],
        }]
    } else {
        let (delay, reason) = if reproduced {
            (
                0,
                "The target reproduced the failure in the PR's test order",
            )
        } else {
            (
                opts.target_recheck_secs
                    .unwrap_or(DEFAULT_TARGET_RECHECK_SECS),
                "CI could not verify the result in the PR's test order",
            )
        };
        hold_for_order(
            store,
            github,
            opts.write_mode.writes_github_outcomes(),
            batch,
            pr,
            &tested,
            unix_now(),
            delay,
            reason,
        )
        .await?
    };
    store.append_journal(&JournalLine {
        kind: "ordered_tip_validation_complete".into(),
        detail: serde_json::json!({
            "batch": batch.0, "revision": revision.0, "run": run.0, "pr": pr.0, "head": tested.0,
            "ordered_files": files,
            "tests": repeated,
            "result": if passed { "passed" } else if reproduced { "reproduced" } else { "unknown" },
        }),
    }).map_err(|e| EffectsError::Ci(e.to_string()))?;
    Ok(events)
}

/// Turn a target run's status into the engine event; a run still going stays pending.
#[allow(clippy::too_many_arguments)]
async fn finish_tip_run(
    store: &StateStore,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    engine: &Engine,
    opts: &RunOptions<'_>,
    batch: coalesce_engine::BatchId,
    base_revision: &Revision,
    run: &CiRunId,
    status: coalesce_effects::CiStatus,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let outcome = match status {
        coalesce_effects::CiStatus::Passed => Some(RunResult::Passed),
        coalesce_effects::CiStatus::Failed { .. } => {
            // Test names only from the log's summary lines: a failed job's name is not a test.
            let (_, log_text) = ci_observed_failure(ci, run).await?;
            let named: Vec<String> = coalesce_parser::digest_ci_log(&log_text)
                .primary_failures
                .iter()
                .map(coalesce_parser::failure_reference_id)
                .filter(|id| !id.is_empty())
                .collect();
            RunResult::from_failed_tests(false, &named)
        }
        coalesce_effects::CiStatus::Cancelled { .. } => None,
        coalesce_effects::CiStatus::Transient { reason } => {
            // Still running (or the poll timed out): read it again on the next tick.
            store
                .append_journal(&JournalLine {
                    kind: "tip_validation_deferred".into(),
                    detail: serde_json::json!({
                        "batch": batch.0,
                        "run": run.0,
                        "reason": reason,
                    }),
                })
                .map_err(|e| EffectsError::Ci(e.to_string()))?;
            return Ok(vec![]);
        }
    };
    // Only a passed run, or a failed run that names its tests, says anything about a test.
    let Some(result) = outcome else {
        return tip_validation_unknown(
            store,
            batch,
            run,
            "target run gave no test result (failed without names, or cancelled)",
        );
    };
    let batch_failed = batch_failed_from_journal(store, batch)?;
    let tip_failed = match &result {
        RunResult::Passed => Vec::new(),
        RunResult::Failed(tests) => tests.clone(),
    };
    let all_failed_on_target = !batch_failed.is_empty()
        && batch_failed.iter().all(|failed| {
            tip_failed
                .iter()
                .any(|tip| pytest_node_ids_match(tip, failed))
        });
    if !all_failed_on_target {
        let journal = store
            .read_journal()
            .map_err(|e| EffectsError::Ci(e.to_string()))?;
        let Some(pr) = isolated_pr(engine, batch)
            .filter(|_| flake_confirmation_tests(&journal, batch).is_some())
        else {
            return tip_validation_unknown(
                store,
                batch,
                run,
                "no repeated named failure was confirmed on the PR's isolated tree",
            );
        };
        let tested = batch_pr_heads_from_journal(store, batch)?.remove(&pr);
        let current = github.pull_head_sha(PullRequestId(pr)).await.ok();
        if tested.is_none() || current != tested {
            return tip_validation_unknown(
                store,
                batch,
                run,
                "current PR head could not be verified against the tested tree",
            );
        }
    }
    if let Some(pr) = isolated_pr(engine, batch) {
        if !all_failed_on_target && graph_cleared_isolated_failure(store, batch, pr, &batch_failed)?
        {
            return request_ordered_target(
                store,
                github,
                ci,
                opts,
                batch,
                PullRequestId(pr),
                base_revision,
                &result,
            )
            .await;
        }
    }
    if let Some(events) = confirm_repeated_failure_on_target(
        store,
        ci,
        batch,
        base_revision,
        run,
        &result,
        all_failed_on_target,
    )
    .await?
    {
        return Ok(events);
    }
    store
        .append_journal(&JournalLine {
            kind: "tip_validation_complete".into(),
            detail: serde_json::json!({
                "batch": batch.0,
                "run": run.0,
                "tip_failed": tip_failed,
            }),
        })
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    store
        .append_journal(&target_run_line(&base_revision.0, &result))
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    redecide_deferred_batches(store, github, engine, opts)
        .await
        .map_err(|e| EffectsError::Ci(e.to_string()))?;

    Ok(vec![EngineEvent::TipValidationComplete {
        batch,
        batch_failed,
        tip_failed,
    }])
}

async fn restore_ordered_passes(
    store: &StateStore,
    github: &GitHubConnector,
    engine: &Engine,
    opts: &RunOptions<'_>,
    journal: &[JournalLine],
) -> Result<Vec<EngineEvent>, EffectsError> {
    let mut events = Vec::new();
    let snapshot = engine.snapshot();
    for &pr in &snapshot.awaiting_target_run {
        let Some(row) = snapshot
            .batches
            .iter()
            .rev()
            .find(|row| row.pull_requests.contains(&pr))
        else {
            continue;
        };
        let Some(pass) = journal
            .iter()
            .rev()
            .find(|line| {
                line.kind == "ordered_tip_validation_complete"
                    && line.detail["batch"].as_u64() == Some(u64::from(row.id.0))
            })
            .filter(|line| line.detail["result"].as_str() == Some("passed"))
        else {
            continue;
        };
        let Some(head) = pass.detail["head"]
            .as_str()
            .map(|head| Revision(head.into()))
        else {
            continue;
        };
        let tests: Vec<String> =
            serde_json::from_value(pass.detail["tests"].clone()).unwrap_or_default();
        if !tests.is_empty()
            && pass.detail["revision"].as_str() == Some(snapshot.target_head_revision.0.as_str())
            && github.pull_head_sha(pr).await.ok().as_ref() == Some(&head)
        {
            events.push(EngineEvent::TipValidationComplete {
                batch: row.id,
                batch_failed: tests,
                tip_failed: vec![],
            });
        } else {
            events.extend(
                hold_for_order(
                    store,
                    github,
                    opts.write_mode.writes_github_outcomes(),
                    row.id,
                    pr,
                    &head,
                    unix_now(),
                    opts.target_recheck_secs
                        .unwrap_or(DEFAULT_TARGET_RECHECK_SECS),
                    "The verified test-order result belongs to an earlier PR or target revision",
                )
                .await?,
            );
        }
    }
    Ok(events)
}

/// Target runs started on an earlier tick with no result yet: read each again; past the
/// limit, its result is unknown and nobody is evicted.
pub async fn resume_pending_tip_runs(
    store: &StateStore,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    engine: &Engine,
    opts: &RunOptions<'_>,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    let mut events = restore_ordered_passes(store, github, engine, opts, &journal).await?;
    let mut polled: HashMap<String, TipPoll> = HashMap::new();
    for pending in pending_tip_runs(&journal) {
        let poll = match polled.entry(pending.run.clone()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.get().clone(),
            std::collections::hash_map::Entry::Vacant(entry) => entry
                .insert(poll_tip_status(store, ci, &pending, target_run_limit(opts)).await?)
                .clone(),
        };
        events.extend(apply_tip_poll(store, github, ci, engine, opts, &pending, poll).await?);
    }
    let journal = store
        .read_journal()
        .map_err(|e| EffectsError::Ci(e.to_string()))?;
    let tip = &engine.snapshot().target_head_revision.0;
    if let Some((completed_at, _)) = journal
        .iter()
        .enumerate()
        .rev()
        .find(|(_, line)| {
            line.kind == TARGET_HEALTH_COMPLETE && line.detail["revision"].as_str() == Some(tip)
        })
        .filter(|(_, line)| line.detail["passed"].is_null())
    {
        for batch in &engine.snapshot().batches {
            if !matches!(batch.status, coalesce_engine::BatchStatus::Testing { .. }) {
                continue;
            }
            let deferred = journal[..completed_at]
                .iter()
                .rev()
                .find(|line| line.detail["batch"].as_u64() == Some(u64::from(batch.id.0)));
            if deferred.is_some_and(|line| {
                line.kind == "ci_poll_deferred"
                    && line.detail["waiting_for_target_health"].as_str() == Some(tip)
            }) {
                events.push(EngineEvent::TipValidationUnknown {
                    batch: batch.id,
                    reason: "target health is unknown after the first batch failure".into(),
                });
            }
        }
    }
    Ok(events)
}

async fn dispatch_one(
    store: &StateStore,
    dispatcher: &HostDispatcherKind,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    engine: &Engine,
    opts: &RunOptions<'_>,
    cmd: EngineCommand,
) -> Result<Vec<EngineEvent>, EffectsError> {
    let snapshot = engine.snapshot();
    if snapshot.target_red_by_run.as_ref() == Some(&snapshot.target_head_revision)
        && matches!(
            cmd,
            EngineCommand::StartBatch { .. } | EngineCommand::RunCi { .. }
        )
    {
        return Ok(vec![]);
    }
    match cmd {
        EngineCommand::StartBatch { batch, .. } if opts.write_mode.dispatches_commands() => {
            journal_batch_pr_heads(store, github, engine, batch).await?;
            dispatcher.dispatch(cmd).await
        }
        EngineCommand::RunCi { batch, revision } if opts.write_mode.dispatches_ci() => {
            dispatch_run_ci(store, github, ci, engine, batch, revision, opts).await
        }
        EngineCommand::RunTipChecks {
            batch,
            base_revision,
        } if opts.write_mode.dispatches_ci() => {
            dispatch_run_tip_checks(store, github, ci, engine, opts, batch, base_revision).await
        }
        EngineCommand::LandTestedRevision {
            batch,
            pull_requests,
            ..
        } if opts.write_mode.dispatches_commands() => {
            dispatch_land_tested(store, github, engine, batch, pull_requests).await
        }
        other => dispatcher.dispatch(other).await,
    }
}

fn deferred_commands_from_journal(
    store: &StateStore,
) -> Result<Vec<EngineCommand>, crate::state_store::StateStoreError> {
    let journal = store.read_journal()?;
    let mut out = Vec::new();
    for line in &journal {
        if line.kind == "command_deferred" {
            let Some(cmd) = line.detail.get("cmd") else {
                continue;
            };
            if let Ok(cmd) = serde_json::from_value::<EngineCommand>(cmd.clone()) {
                out.push(cmd);
            }
            continue;
        }
        if line.kind == "command_dispatched" {
            let Some(dispatched) = line.detail.get("cmd").and_then(|v| v.as_str()) else {
                continue;
            };
            out.retain(|c| format!("{c:?}") != dispatched);
        }
    }
    Ok(out)
}

pub(crate) fn batch_waiting_for_target_health(journal: &[JournalLine], batch: BatchId) -> bool {
    journal
        .iter()
        .rev()
        .find(|line| line.detail["batch"].as_u64() == Some(u64::from(batch.0)))
        .and_then(|line| line.detail["waiting_for_target_health"].as_str())
        .is_some_and(|tip| last_target_health(journal, tip) != Some(true))
}

fn deferred_ci_poll_commands(
    store: &StateStore,
    engine: &Engine,
) -> Result<Vec<EngineCommand>, crate::state_store::StateStoreError> {
    let journal = store.read_journal()?;
    let snap = engine.snapshot();
    let mut cmds = Vec::new();
    for batch in &snap.batches {
        let coalesce_engine::BatchStatus::Testing { revision } = &batch.status else {
            continue;
        };
        let batch_key = batch.id.0 as u64;
        let mut needs_poll = false;
        for line in journal.iter().rev() {
            if line.detail.get("batch").and_then(|v| v.as_u64()) != Some(batch_key) {
                continue;
            }
            if line.kind == "ci_poll_deferred" {
                needs_poll = line.detail["waiting_for_target_health"]
                    .as_str()
                    .is_none_or(|tip| last_target_health(&journal, tip).is_some());
            }
            break;
        }
        if needs_poll {
            cmds.push(EngineCommand::RunCi {
                batch: batch.id,
                revision: revision.clone(),
            });
        }
    }
    Ok(cmds)
}

fn journal_command_deferred(
    store: &StateStore,
    cmd: &EngineCommand,
    reason: &str,
) -> Result<(), crate::state_store::StateStoreError> {
    store.append_journal(&JournalLine {
        kind: "command_deferred".into(),
        detail: serde_json::json!({ "cmd": cmd, "reason": reason }),
    })
}

fn dispatch_error_deferrable(err: &EffectsError) -> Option<String> {
    let msg = err.to_string();
    let transient = |m: &str| {
        m.contains("502")
            || m.contains("503")
            || m.contains("504")
            || m.contains("429")
            || m.to_lowercase().contains("timeout")
    };
    match err {
        EffectsError::Vcs(m) if transient(m) => Some(msg),
        EffectsError::Ci(m) if transient(m) => Some(msg),
        _ => None,
    }
}

/// After each reconcile `step`, drain emitted commands (start batch → CI → land).
#[allow(clippy::too_many_arguments)]
pub async fn drain_command_queue(
    engine: &mut Engine,
    store: &StateStore,
    host: &HostReconcileView,
    observe_github: Option<&GitHubConnector>,
    observe_depot: Option<&DepotConnector>,
    dispatcher: Option<&HostDispatcherKind>,
    github: &GitHubConnector,
    ci: &HostCi<'_>,
    opts: &RunOptions<'_>,
    initial: Vec<EngineCommand>,
) -> Result<usize, CommandExecError> {
    let mut pending: VecDeque<EngineCommand> = initial.into();
    for cmd in deferred_commands_from_journal(store)
        .map_err(CommandExecError::State)?
        .into_iter()
        .chain(deferred_ci_poll_commands(store, engine).map_err(CommandExecError::State)?)
    {
        pending.push_front(cmd);
    }
    let mut deferred_tree: Option<EngineCommand> = None;
    let mut executed = 0usize;

    loop {
        if let Some(cmd) = try_release_deferred(&mut deferred_tree, engine) {
            pending.push_front(cmd);
        }
        let Some(cmd) = pending.pop_front() else {
            break;
        };
        if !opts.write_mode.may_dispatch(&cmd) {
            let kind = if opts.write_mode == RunWriteMode::ShadowSimulate {
                "command_shadow_skipped"
            } else {
                "command_skipped_dry_run"
            };
            journal_command(store, kind, &cmd)?;
            if opts.write_mode == RunWriteMode::ShadowObserve {
                for event in shadow_observe_events_for_skipped(host, &cmd) {
                    if let EngineEvent::BatchCiFailed { batch, reason, .. } = &event {
                        if opts.failure_fixture.is_some() {
                            if let Some(fixture) = opts.failure_fixture {
                                let pipeline = run_failure_pipeline(fixture)?;
                                journal_failure_pipeline(store, *batch, &pipeline, reason)?;
                            }
                        } else if opts.failure_workspace.is_some() {
                            let _ = crate::failure_observe::record_failure_decision(
                                store,
                                host,
                                observe_github,
                                observe_depot,
                                engine,
                                *batch,
                                reason,
                                opts.failure_fixture,
                                opts.failure_workspace,
                            )
                            .await;
                        }
                    }
                    let step = engine.step(event)?;
                    for next in step.commands {
                        pending.push_back(next);
                    }
                }
            }
            continue;
        }
        if defer_speculative_tree_if_needed(store, engine, &cmd)? {
            deferred_tree = Some(cmd);
            continue;
        }
        let Some(dispatcher) = dispatcher else {
            return Err(CommandExecError::Effects(EffectsError::Ci(
                "shadow observe cannot dispatch live commands".into(),
            )));
        };
        journal_command(store, "command_dispatched", &cmd)?;
        let cmd_for_defer = cmd.clone();
        let events = match dispatch_one(store, dispatcher, github, ci, engine, opts, cmd).await {
            Ok(events) => events,
            Err(e) => {
                if let Some(reason) = dispatch_error_deferrable(&e) {
                    journal_command_deferred(store, &cmd_for_defer, &reason)
                        .map_err(CommandExecError::State)?;
                    store
                        .append_journal(&JournalLine {
                            kind: "command_dispatch_deferred".into(),
                            detail: serde_json::json!({ "reason": reason }),
                        })
                        .map_err(CommandExecError::State)?;
                    continue;
                }
                return Err(CommandExecError::Effects(e));
            }
        };
        executed += 1;
        for event in events {
            if let EngineEvent::BatchCiFailed {
                batch,
                reason,
                kind,
                ..
            } = &event
            {
                if *kind == coalesce_engine::CiFailureKind::BrokenBase {
                    continue;
                }
                if opts.failure_workspace.is_none() {
                    if let Some(fixture) = opts.failure_fixture {
                        let pipeline = run_failure_pipeline(fixture)?;
                        journal_failure_pipeline(store, *batch, &pipeline, reason)?;
                    }
                }
            }
            let step = engine.step(event)?;
            for next in step.commands {
                pending.push_back(next);
            }
        }
    }
    Ok(executed)
}

pub type MemoryDispatcher = CommandDispatcher<MemoryConnector, MemoryConnector, MemoryConnector>;

/// Memory ports for integration tests (shadow-run #14).
pub async fn drain_memory_command_queue(
    engine: &mut Engine,
    store: &StateStore,
    memory: &MemoryConnector,
    opts: &RunOptions<'_>,
    initial: Vec<EngineCommand>,
) -> Result<usize, CommandExecError> {
    let dispatcher = CommandDispatcher::new(memory.clone(), memory.clone(), memory.clone());
    let mut pending: VecDeque<EngineCommand> = initial.into();
    let mut deferred_tree: Option<EngineCommand> = None;
    let mut executed = 0usize;

    loop {
        if let Some(cmd) = try_release_deferred(&mut deferred_tree, engine) {
            pending.push_front(cmd);
        }
        let Some(cmd) = pending.pop_front() else {
            break;
        };
        if !opts.write_mode.may_dispatch(&cmd) {
            journal_command(store, "command_skipped_dry_run", &cmd)?;
            continue;
        }
        if defer_speculative_tree_if_needed(store, engine, &cmd)? {
            deferred_tree = Some(cmd);
            continue;
        }
        if let EngineCommand::RunCi { batch, .. } = &cmd {
            store.append_journal(&JournalLine {
                kind: "ci_run_started".into(),
                detail: serde_json::json!({
                    "batch": batch.0,
                    "run": format!("memory-run-{}", batch.0),
                }),
            })?;
        }
        journal_command(store, "command_dispatched", &cmd)?;
        let events = dispatcher.dispatch(cmd).await?;
        executed += 1;
        for event in events {
            let step = engine.step(event)?;
            for next in step.commands {
                pending.push_back(next);
            }
        }
    }
    Ok(executed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use coalesce_connectors::GitHubConfig;
    use coalesce_engine::EngineConfig;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn cancelled_or_unnamed_isolated_ci_retries_once_and_explains_a_hold() {
        use wiremock::matchers::body_json;

        for (initial, retry, passes, notice) in [
            ("cancelled", "finished", true, None),
            ("cancelled", "cancelled", false, Some("The initial run was cancelled and its rerun did not pass.")),
            ("failed", "failed", false, Some("The same jobs failed on both attempts without a named test. Failing CI jobs were `lint`.")),
        ] {
            let server = MockServer::start().await;
            let mut config = coalesce_connectors::DepotConfig::new("proj", "acme", "queue").with_token("test-token");
            config.api_base = server.uri();
            let depot = DepotConnector::new(config).unwrap();
            let ci = HostCi::Depot(&depot);
            let github = GitHubConnector::new(GitHubConfig {
                api_base: server.uri(),
                token: Some("test-token".into()),
                ..GitHubConfig::new("acme", "queue")
            }).unwrap();
            for (id, status) in [("original", initial), ("retry", retry)] {
                Mock::given(method("POST"))
                    .and(path("/depot.ci.v1.CIService/GetRunStatus"))
                    .and(body_json(serde_json::json!({"runId": id})))
                    .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "status": status,
                        "workflows": [{"jobs": [{"jobId": "lint-id", "jobDisplayName": "lint", "status": status}]}]
                    })))
                    .mount(&server).await;
            }
            Mock::given(method("POST")).and(path("/depot.ci.v1.CIService/DispatchWorkflow"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"runId": "retry"})))
                .expect(1).mount(&server).await;
            if let Some(notice) = notice {
                Mock::given(method("POST")).and(path("/repos/acme/queue/issues/1/comments"))
                    .and(body_json(serde_json::json!({
                        "body": format!("**Merge queue:** Held after inconclusive isolated CI. {notice} A new commit can retry validation.")
                    })))
                    .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({})))
                    .expect(1).mount(&server).await;
            }
            let mut engine = Engine::new(EngineConfig { max_batch_size: 1, ..EngineConfig::default() });
            engine.step(EngineEvent::Enqueue {
                pr: PullRequestId(1), priority: 0, integration_deferred: false,
                prerequisites_met: true, depends_on: vec![], lane: String::new(),
                arm_generation: 0, max_batch_size_override: None,
            }).unwrap();
            let batch = engine.snapshot().batches[0].id;
            let revision = Revision("tree".into());
            engine.step(EngineEvent::BatchRevisionReady { batch, revision: revision.clone() }).unwrap();
            let directory = tempfile::tempdir().unwrap();
            let store = StateStore::new(directory.path());
            store.ensure_dir().unwrap();
            store.append_journal(&JournalLine {
                kind: "ci_run_started".into(),
                detail: serde_json::json!({"batch": batch.0, "run": "depot-run-original"}),
            }).unwrap();
            let opts = RunOptions { write_mode: RunWriteMode::Live, failure_fixture: None,
                failure_workspace: None, flake_redispatch: true,
                target_run_limit_secs: None, target_recheck_secs: None };
            for _ in 0..2 {
                let events = dispatch_run_ci(&store, &github, &ci, &engine, batch, revision.clone(), &opts).await.unwrap();
                if passes {
                    assert_eq!(events, vec![EngineEvent::BatchCiPassed { batch }]);
                } else {
                    assert!(matches!(events.as_slice(), [EngineEvent::BatchFlakeHeld { .. }]));
                }
            }
            assert!(flake_confirmation_tests(&store.read_journal().unwrap(), batch).is_none());
            server.verify().await;
        }
    }

    #[test]
    fn scoped_probe_receipt_must_describe_the_selected_checks_and_exact_tree() {
        let probe = ScopedProbe {
            revision: Revision("tree".into()),
            checks: vec!["unit".into()],
        };
        let receipt = r#"COALESCE_CHECKS {"revision":"tree","checks":["unit"]}"#;
        assert!(verified_scoped_probe(receipt, &probe));
        assert!(!verified_scoped_probe(
            r#"COALESCE_CHECKS {"revision":"old","checks":["unit"]}"#,
            &probe
        ));
        assert!(!verified_scoped_probe(
            r#"COALESCE_CHECKS {"revision":"tree","checks":["lint"]}"#,
            &probe
        ));
        assert!(!verified_scoped_probe(
            &format!("{receipt}\n{receipt}"),
            &probe
        ));
    }

    #[tokio::test]
    async fn an_unverified_original_target_uses_a_recoverable_hold() {
        use coalesce_connectors::GitHubConfig;
        use coalesce_engine::EngineConfig;
        let github = GitHubConnector::new(GitHubConfig {
            token: Some("local-test".into()),
            ..GitHubConfig::new("example", "queue")
        })
        .unwrap();
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            ..EngineConfig::default()
        });
        let pr = PullRequestId(9);
        engine
            .step(EngineEvent::Enqueue {
                pr,
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
        let mut snapshot = engine.snapshot().clone();
        let batch = snapshot.batches[0].id;
        let current = Revision("current".into());
        snapshot.target_head_revision = current.clone();
        snapshot.batches[0].tested_base_revision = Some(Revision("previous".into()));
        let engine = Engine::from_snapshot(snapshot);
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path());
        store.ensure_dir().unwrap();
        let opts = RunOptions {
            write_mode: RunWriteMode::ShadowSimulate,
            failure_fixture: None,
            failure_workspace: None,
            flake_redispatch: false,
            target_run_limit_secs: None,
            target_recheck_secs: None,
        };
        let events = dispatch_run_tip_checks(
            &store,
            &github,
            &HostCi::GitHubActions(&github),
            &engine,
            &opts,
            batch,
            current,
        )
        .await
        .unwrap();
        assert!(matches!(events.as_slice(),
            [EngineEvent::TipValidationUnknown { batch: held, .. }] if *held == batch
        ));
    }

    #[tokio::test]
    async fn graph_rank_alone_cannot_hold_a_passing_isolated_pr() {
        use coalesce_connectors::GitHubConfig;
        use coalesce_engine::EngineConfig;
        let github = GitHubConnector::new(GitHubConfig {
            token: Some("local-test".into()),
            ..GitHubConfig::new("example", "queue")
        })
        .unwrap();
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            ..EngineConfig::default()
        });
        let pr = PullRequestId(1);
        engine
            .step(EngineEvent::Enqueue {
                pr,
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
        let batch = engine.snapshot().batches[0].id;
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path());
        store.ensure_dir().unwrap();
        for (kind, detail) in [
            (
                "batch_pr_heads",
                serde_json::json!({"batch": 12, "heads": {"1":"current","2":"other"}}),
            ),
            (
                "graph_suspect_rank",
                serde_json::json!({
                    "batch": 12, "failed": "tests/queue.test.ts > example",
                    "suspects": [{"pr": 1, "score": 5.0}, {"pr": 2, "score": 1.0}],
                }),
            ),
            (
                "batch_pr_heads",
                serde_json::json!({"batch": batch.0, "heads": {"1":"current"}}),
            ),
        ] {
            store
                .append_journal(&JournalLine {
                    kind: kind.into(),
                    detail,
                })
                .unwrap();
        }
        let opts = RunOptions {
            write_mode: RunWriteMode::ShadowSimulate,
            failure_fixture: None,
            failure_workspace: None,
            flake_redispatch: false,
            target_run_limit_secs: None,
            target_recheck_secs: None,
        };
        assert!(isolated_pass_hold(&store, &github, &engine, &opts, batch)
            .await
            .unwrap()
            .is_none());
        let target = &engine.snapshot().target_head_revision;
        store
            .append_journal(&target_run_line(&target.0, &RunResult::Passed))
            .unwrap();
        store
            .append_journal(&JournalLine {
                kind: "ranked_solo_failure".into(),
                detail: serde_json::json!({
                    "pr": 1, "head": "current", "target": target, "run": "isolated",
                    "tests": ["tests/queue.test.ts > example"],
                }),
            })
            .unwrap();
        assert!(matches!(
            isolated_pass_hold(&store, &github, &engine, &opts, batch)
                .await
                .unwrap(),
            Some(EngineEvent::BatchFlakeHeld { .. })
        ));
    }

    #[test]
    fn ranked_failures_hold_only_the_same_head_with_a_unique_positive_signal() {
        let test = "tests/probe.test.ts > example";
        let evidence = [
            JournalLine {
                kind: "batch_pr_heads".into(),
                detail: serde_json::json!({
                    "batch": 4, "heads": {"1": "old", "2": "other"}
                }),
            },
            JournalLine {
                kind: "graph_suspect_rank".into(),
                detail: serde_json::json!({
                    "batch": 4, "failed": test, "suspects": [{"pr": 1, "score": 5.0}, {"pr": 2, "score": 0.0}]
                }),
            },
        ];
        assert_eq!(
            ranked_failed_tests(&evidence, 1, &Revision("old".into())),
            vec![test]
        );
        assert!(ranked_failed_tests(&evidence, 1, &Revision("new".into())).is_empty());
        assert!(ranked_failed_tests(&evidence, 2, &Revision("other".into())).is_empty());
    }

    #[test]
    fn only_the_same_named_vitest_case_corroborates_an_isolated_failure() {
        let first = named_batch_tests(" FAIL tests/cart.test.ts > cart > resets [empty]");
        let different = named_batch_tests(" FAIL tests/cart.test.ts > cart > resets [filled]");
        assert!(repeated_test_failures(&first, &different).is_empty());
        assert_eq!(repeated_test_failures(&first, &first), first);
        let file_only = named_batch_tests(" FAIL tests/cart.test.ts");
        assert!(repeated_test_failures(&file_only, &file_only).is_empty());
        let journal = [JournalLine {
            kind: "flake_target_confirmation_required".into(),
            detail: serde_json::json!({"batch": 1, "tests": file_only, "solo_failures": 3}),
        }];
        assert!(flake_confirmation_tests(&journal, BatchId(1)).is_none());
    }

    #[test]
    fn flake_history_is_scoped_to_the_test_and_tested_pr_head() {
        let journal = [JournalLine {
            kind: "flake_rerun_passed".into(),
            detail: serde_json::json!({"batch": 8, "heads": {"1": "old"}, "tests": ["tests/example.py::test_a"]}),
        }];
        let heads = HashMap::from([(1, Revision("old".into()))]);
        let tests = ["tests/example.py::test_a".into()];
        assert!(recurring_flake(&journal, BatchId(9), &heads, &tests));
        assert!(!recurring_flake(
            &journal,
            BatchId(9),
            &heads,
            &["tests/example.py::test_b".into()]
        ));
        assert!(!recurring_flake(&journal, BatchId(8), &heads, &tests));
        let new_heads = HashMap::from([(1, Revision("new".into())), (2, Revision("old".into()))]);
        assert!(!recurring_flake(&journal, BatchId(9), &new_heads, &tests));
    }

    #[tokio::test]
    async fn a_named_flake_can_land_after_two_passing_reruns() {
        check_named_flake_confirmation("finished", "finished").await;
    }

    #[tokio::test]
    async fn a_repeated_flake_holds_the_pr_and_its_stack() {
        check_named_flake_confirmation("finished", "failed").await;
    }

    #[tokio::test]
    async fn two_consecutive_flakes_do_not_authorize_rejection() {
        check_named_flake_confirmation("failed", "finished").await;
    }

    #[tokio::test]
    async fn three_identical_isolated_failures_start_target_validation() {
        check_named_flake_confirmation("failed", "failed").await;
    }

    async fn check_named_flake_confirmation(first_retry_status: &str, final_status: &str) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use wiremock::matchers::body_json;
        let server = MockServer::start().await;
        let mut config =
            coalesce_connectors::DepotConfig::new("proj", "acme", "queue").with_token("test-token");
        config.api_base = server.uri();
        let depot = DepotConnector::new(config).unwrap();
        let ci = HostCi::Depot(&depot);
        let github = GitHubConnector::new(GitHubConfig {
            api_base: server.uri(),
            token: Some("test-token".into()),
            ..GitHubConfig::new("acme", "queue")
        })
        .unwrap();
        Mock::given(method("GET"))
            .and(path("/repos/acme/queue/pulls/1/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"filename": "tests/test_linked.py"}
            ])))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/depot.ci.v1.CIService/GetRunStatus"))
            .and(body_json(serde_json::json!({"runId": "first"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "status": "failed",
                "workflows": [{"jobs": [{"jobId": "pytest", "status": "failed"}]}]
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/depot.ci.v1.CIService/GetJobAttemptLogs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "lines": [{"body": "FAILED tests/test_linked.py::test_owned - AssertionError"}],
                "hasMore": false,
            })))
            .mount(&server)
            .await;
        let dispatches = AtomicUsize::new(0);
        Mock::given(method("POST"))
            .and(path("/depot.ci.v1.CIService/DispatchWorkflow"))
            .respond_with(move |_: &wiremock::Request| {
                let index = dispatches.fetch_add(1, Ordering::Relaxed);
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"runId": format!("retry-{index}")}))
            })
            .expect(2)
            .mount(&server)
            .await;
        for (id, status) in [("retry-0", first_retry_status), ("retry-1", final_status)] {
            Mock::given(method("POST"))
                .and(path("/depot.ci.v1.CIService/GetRunStatus"))
                .and(body_json(serde_json::json!({"runId": id})))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "status": status,
                    "workflows": [{"jobs": [{"jobId": "pytest", "status": status}]}]
                })))
                .mount(&server)
                .await;
        }
        let repeated_break = first_retry_status == "failed" && final_status == "failed";
        Mock::given(method("POST"))
            .and(path("/repos/acme/queue/issues/1/comments"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({})))
            .expect(u64::from(!repeated_break))
            .mount(&server)
            .await;

        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            solo_unknown_tip_validation: true,
            ..EngineConfig::default()
        });
        let pr = PullRequestId(1);
        engine
            .step(EngineEvent::Enqueue {
                pr,
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
        let batch = engine.snapshot().batches[0].id;
        let revision = Revision("tested-tree".into());
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch,
                revision: revision.clone(),
            })
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path());
        store.ensure_dir().unwrap();
        store
            .append_journal(&JournalLine {
                kind: "ci_run_started".into(),
                detail: serde_json::json!({"batch": batch.0, "run": "depot-run-first"}),
            })
            .unwrap();
        let opts = RunOptions {
            write_mode: RunWriteMode::Live,
            failure_fixture: None,
            failure_workspace: None,
            flake_redispatch: true,
            target_run_limit_secs: None,
            target_recheck_secs: None,
        };
        let events = dispatch_run_ci(&store, &github, &ci, &engine, batch, revision, &opts)
            .await
            .unwrap();
        assert_eq!(events.len(), 1);
        let step = engine.step(events.into_iter().next().unwrap()).unwrap();
        if repeated_break {
            assert!(step
                .commands
                .iter()
                .any(|command| matches!(command, EngineCommand::RunTipChecks { .. })));
            assert_eq!(
                flake_confirmation_tests(&store.read_journal().unwrap(), batch),
                Some(vec!["tests/test_linked.py::test_owned".into()])
            );
            server.verify().await;
            return;
        }
        let lands = step
            .commands
            .iter()
            .any(|command| matches!(command, EngineCommand::LandTestedRevision { .. }));
        assert_eq!(
            lands,
            first_retry_status == "finished" && final_status == "finished"
        );
        if first_retry_status == "failed" || final_status == "failed" {
            assert!(step.snapshot.flake_held.contains(&pr));
            for (number, depends_on) in [(2, vec![pr]), (3, vec![])] {
                engine
                    .step(EngineEvent::Enqueue {
                        pr: PullRequestId(number),
                        priority: 0,
                        integration_deferred: false,
                        prerequisites_met: true,
                        depends_on,
                        lane: String::new(),
                        arm_generation: 0,
                        max_batch_size_override: None,
                    })
                    .unwrap();
            }
            let next = engine.snapshot().batches.last().unwrap();
            assert_eq!(next.pull_requests, [PullRequestId(3)]);
            assert!(next.speculative_base.is_empty());
            let next_batch = next.id;
            engine
                .step(EngineEvent::BatchRevisionReady {
                    batch: next_batch,
                    revision: Revision("independent".into()),
                })
                .unwrap();
            let step = engine
                .step(EngineEvent::BatchCiPassed { batch: next_batch })
                .unwrap();
            assert!(step.commands.iter().any(|command| matches!(command,
            EngineCommand::LandTestedRevision { pull_requests, .. } if pull_requests == &[PullRequestId(3)]
        )));
        }
        assert!(!store
            .read_journal()
            .unwrap()
            .iter()
            .any(|line| line.kind == "tip_run_started"));
        let unconfirmed_target = finish_tip_run(
            &store,
            &github,
            &ci,
            &engine,
            &opts,
            batch,
            &engine.snapshot().target_head_revision,
            &CiRunId("unconfirmed-target".into()),
            CiStatus::Passed,
        )
        .await
        .unwrap();
        assert!(matches!(
            unconfirmed_target.as_slice(),
            [EngineEvent::TipValidationUnknown { .. }]
        ));
        server.verify().await;
    }

    #[tokio::test]
    async fn repeated_failure_requires_distinct_passing_target_runs() {
        let server = MockServer::start().await;
        let mut config =
            coalesce_connectors::DepotConfig::new("proj", "acme", "queue").with_token("test-token");
        config.api_base = server.uri();
        let depot = DepotConnector::new(config).unwrap();
        let ci = HostCi::Depot(&depot);
        Mock::given(method("POST"))
            .and(path("/depot.ci.v1.CIService/DispatchWorkflow"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"runId": "second"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path());
        store.ensure_dir().unwrap();
        let batch = BatchId(7);
        let tip = Revision("tip".into());
        store.append_journal(&JournalLine {
            kind: "flake_target_confirmation_required".into(),
            detail: serde_json::json!({"batch": batch.0, "tests": ["tests/example.py::test_a"], "solo_failures": 3}),
        }).unwrap();
        for _ in 0..2 {
            assert_eq!(
                confirm_repeated_failure_on_target(
                    &store,
                    &ci,
                    batch,
                    &tip,
                    &CiRunId("depot-run-first".into()),
                    &RunResult::Passed,
                    false
                )
                .await
                .unwrap(),
                Some(vec![]),
            );
        }
        assert_eq!(
            confirm_repeated_failure_on_target(
                &store,
                &ci,
                batch,
                &tip,
                &CiRunId("depot-run-second".into()),
                &RunResult::Passed,
                false
            )
            .await
            .unwrap(),
            None
        );
        server.verify().await;
    }

    #[tokio::test]
    async fn first_shared_failure_and_recheck_only_run_target_ci_until_it_passes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use wiremock::matchers::body_json;

        let server = MockServer::start().await;
        let mut config =
            coalesce_connectors::DepotConfig::new("proj", "acme", "queue").with_token("test-token");
        config.api_base = server.uri();
        let depot = DepotConnector::new(config).unwrap();
        let ci = HostCi::Depot(&depot);
        let github = GitHubConnector::new(GitHubConfig {
            api_base: server.uri(),
            token: Some("test-token".into()),
            ..GitHubConfig::new("acme", "queue")
        })
        .unwrap();
        let dispatches = AtomicUsize::new(0);
        Mock::given(method("POST"))
            .and(path("/depot.ci.v1.CIService/DispatchWorkflow"))
            .and(body_json(serde_json::json!({
                "repo": "acme/queue", "workflow": ".depot/workflows/pr-checks.yml",
                "ref": "tip", "inputs": { "batch_id": "0", "depot_project": "proj" },
            })))
            .respond_with(move |_: &wiremock::Request| {
                let id = dispatches.fetch_add(1, Ordering::Relaxed);
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"runId": format!("target-{id}")}))
            })
            .expect(2)
            .mount(&server)
            .await;
        for (run, status) in [
            ("batch", "failed"),
            ("target-0", "failed"),
            ("target-1", "finished"),
        ] {
            let response = if run == "target-0" {
                serde_json::json!({
                    "status": status, "workflows": [{"jobs": [{"jobId": "failed-job", "status": "failed"}]}],
                })
            } else {
                serde_json::json!({"status": status})
            };
            Mock::given(method("POST"))
                .and(path("/depot.ci.v1.CIService/GetRunStatus"))
                .and(body_json(serde_json::json!({"runId": run})))
                .respond_with(ResponseTemplate::new(200).set_body_json(response))
                .expect(if run == "target-0" { 2 } else { 1 })
                .mount(&server)
                .await;
        }
        Mock::given(method("POST"))
            .and(path("/depot.ci.v1.CIService/GetJobAttemptLogs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "lines": [{"body": "FAILED tests/test_example.py::test_failure - AssertionError"}],
                "hasMore": false,
            })))
            .expect(1)
            .mount(&server)
            .await;

        let tip = Revision("tip".into());
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 2,
            ..EngineConfig::default()
        });
        engine
            .step(EngineEvent::TargetBranchAdvanced {
                revision: tip.clone(),
                force: false,
            })
            .unwrap();
        for number in [1, 2] {
            engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(number),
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
        let batch = engine.snapshot().batches[0].id;
        let revision = Revision("batch-tree".into());
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch,
                revision: revision.clone(),
            })
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path());
        store.ensure_dir().unwrap();
        store
            .append_journal(&JournalLine {
                kind: "ci_run_started".into(),
                detail: serde_json::json!({"batch": batch.0, "run": "depot-run-batch"}),
            })
            .unwrap();
        let opts = RunOptions {
            write_mode: RunWriteMode::Live,
            failure_fixture: None,
            failure_workspace: None,
            flake_redispatch: true,
            target_run_limit_secs: None,
            target_recheck_secs: None,
        };
        assert!(
            dispatch_run_ci(&store, &github, &ci, &engine, batch, revision, &opts)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(deferred_ci_poll_commands(&store, &engine)
            .unwrap()
            .is_empty());
        for expected_pass in [false, true] {
            let events = resume_pending_tip_runs(&store, &github, &ci, &engine, &opts)
                .await
                .unwrap();
            assert_eq!(
                events,
                vec![EngineEvent::TargetHealthChecked {
                    revision: tip.clone(),
                    passed: expected_pass
                }]
            );
            let step = engine.step(events.into_iter().next().unwrap()).unwrap();
            assert_eq!(step.snapshot.queue_halted, !expected_pass);
            assert_eq!(
                step.commands
                    .iter()
                    .any(|command| matches!(command, EngineCommand::StartBatch { .. })),
                expected_pass,
            );
            if !expected_pass {
                assert!(start_target_health_check(&store, &ci, &tip, true)
                    .await
                    .unwrap()
                    .is_empty());
            }
        }
        server.verify().await;
    }

    #[tokio::test]
    async fn unknown_target_health_holds_only_the_failed_shared_batch() {
        for status in ["cancelled", "failed"] {
            assert_unknown_target_health_holds_only_the_failed_shared_batch(status).await;
        }
    }

    async fn assert_unknown_target_health_holds_only_the_failed_shared_batch(status: &str) {
        let server = MockServer::start().await;
        let mut config =
            coalesce_connectors::DepotConfig::new("proj", "acme", "queue").with_token("test-token");
        config.api_base = server.uri();
        let depot = DepotConnector::new(config).unwrap();
        let ci = HostCi::Depot(&depot);
        let github = GitHubConnector::new(GitHubConfig {
            api_base: server.uri(),
            token: Some("test-token".into()),
            ..GitHubConfig::new("acme", "queue")
        })
        .unwrap();
        Mock::given(method("POST"))
            .and(path("/depot.ci.v1.CIService/GetRunStatus"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "status": status
            })))
            .expect(if status == "failed" { 2 } else { 1 })
            .mount(&server)
            .await;

        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 2,
            ..EngineConfig::default()
        });
        let tip = engine.snapshot().target_head_revision.clone();
        for number in 1..=3 {
            engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(number),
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
        let batch = engine.snapshot().batches[0].id;
        assert_eq!(
            engine.snapshot().batches[0].pull_requests,
            [PullRequestId(1), PullRequestId(2)]
        );
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch,
                revision: Revision("failed-batch".into()),
            })
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let store = StateStore::new(directory.path());
        store.ensure_dir().unwrap();
        for (kind, detail) in [
            (
                "ci_poll_deferred",
                serde_json::json!({
                    "batch": batch.0, "waiting_for_target_health": tip.0,
                }),
            ),
            (
                TARGET_HEALTH_STARTED,
                serde_json::json!({
                    "revision": tip.0, "run": "depot-run-target-check", "started_at": unix_now(),
                }),
            ),
        ] {
            store
                .append_journal(&JournalLine {
                    kind: kind.into(),
                    detail,
                })
                .unwrap();
        }
        let opts = RunOptions {
            write_mode: RunWriteMode::ShadowSimulate,
            failure_fixture: None,
            failure_workspace: None,
            flake_redispatch: false,
            target_run_limit_secs: None,
            target_recheck_secs: None,
        };
        let events = resume_pending_tip_runs(&store, &github, &ci, &engine, &opts)
            .await
            .unwrap();
        assert!(
            matches!(events.as_slice(), [EngineEvent::TipValidationUnknown { batch: held, .. }] if *held == batch)
        );
        engine.step(events[0].clone()).unwrap();
        assert!(!engine.snapshot().queue_halted);
        assert_eq!(
            engine.snapshot().held_until_target_moves,
            [PullRequestId(1), PullRequestId(2)].into()
        );
        engine.step(EngineEvent::FlushBatchFormation).unwrap();
        let next = engine.snapshot().batches.last().unwrap();
        assert_eq!(next.pull_requests, [PullRequestId(3)]);
        assert!(next.speculative_base.is_empty());
        let next_batch = next.id;
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: next_batch,
                revision: Revision("healthy-batch".into()),
            })
            .unwrap();
        let step = engine
            .step(EngineEvent::BatchCiPassed { batch: next_batch })
            .unwrap();
        assert!(step.commands.iter().any(|command| matches!(command,
            EngineCommand::LandTestedRevision { pull_requests, .. } if pull_requests == &[PullRequestId(3)]
        )));
        assert!(
            resume_pending_tip_runs(&store, &github, &ci, &engine, &opts)
                .await
                .unwrap()
                .is_empty()
        );
        server.verify().await;
    }

    #[tokio::test]
    async fn ordered_target_dispatch_requires_a_verified_receipt_before_rejection() {
        use wiremock::matchers::body_json;
        for (target_passed, valid_receipt) in [(true, true), (false, true), (true, false)] {
            let server = MockServer::start().await;
            let mut config = coalesce_connectors::DepotConfig::new("proj", "acme", "queue")
                .with_token("test-token");
            config.api_base = server.uri();
            config.ordered_ci_workflow = Some("ordered.yml".into());
            let depot = DepotConnector::new(config).unwrap();
            let ci = HostCi::Depot(&depot);
            let github = GitHubConnector::new(GitHubConfig {
                api_base: server.uri(),
                token: Some("test-token".into()),
                ..GitHubConfig::new("acme", "queue")
            })
            .unwrap();
            Mock::given(method("GET"))
                .and(path("/repos/acme/queue/pulls/1"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({"head": {"sha": "pr-head"}})),
                )
                .mount(&server)
                .await;

            let tip = Revision("target-sha".into());
            let files = ["tests/order_state.py", "tests/test_target.py"];
            let test = "tests/test_target.py::test_check";
            Mock::given(method("POST")).and(path("/depot.ci.v1.CIService/DispatchWorkflow"))
                .and(body_json(serde_json::json!({
                    "repo": "acme/queue", "workflow": "ordered.yml", "ref": tip.0,
                    "inputs": { "batch_id": "0", "depot_project": "proj",
                                "coalesce_test_order": serde_json::json!({"files": files, "tests": [test]}).to_string() }
                })))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"runId": "ordered"})))
                .expect(1).mount(&server).await;
            let status = if target_passed { "finished" } else { "failed" };
            Mock::given(method("POST")).and(path("/depot.ci.v1.CIService/GetRunStatus"))
                .and(body_json(serde_json::json!({"runId": "ordered"})))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "status": status, "workflows": [{"jobs": [{"jobId": "ordered-job", "status": status}]}],
                })))
                .expect(2).mount(&server).await;
            let receipt = format!(
                "COALESCE_TEST_ORDER_V1 {}",
                serde_json::json!({
                    "revision": tip.0, "files": files,
                    "tests": if valid_receipt { vec![test] } else { vec![] },
                })
            );
            let mut lines = vec![serde_json::json!({"body": receipt})];
            if !target_passed {
                lines.push(serde_json::json!({"body": format!("FAILED {test} - order defect")}));
            }
            Mock::given(method("POST"))
                .and(path("/depot.ci.v1.CIService/GetJobAttemptLogs"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({"lines": lines, "hasMore": false})),
                )
                .expect(1)
                .mount(&server)
                .await;

            let mut engine = Engine::new(EngineConfig {
                max_batch_size: 1,
                ..EngineConfig::default()
            });
            engine
                .step(EngineEvent::TargetBranchAdvanced {
                    revision: tip.clone(),
                    force: false,
                })
                .unwrap();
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
            let batch = engine.snapshot().batches[0].id;
            engine
                .step(EngineEvent::BatchRevisionReady {
                    batch,
                    revision: Revision("tested".into()),
                })
                .unwrap();
            engine
                .step(EngineEvent::BatchCiFailed {
                    batch,
                    kind: coalesce_engine::CiFailureKind::Unknown,
                    reason: "failed twice".into(),
                    culprit_belief: None,
                    failure_evidence: None,
                })
                .unwrap();
            let dir = tempfile::tempdir().unwrap();
            let store = StateStore::new(dir.path());
            store.ensure_dir().unwrap();
            for (kind, detail) in [
                (
                    "batch_pr_heads",
                    serde_json::json!({"batch": batch.0, "heads": {"1": "pr-head"}}),
                ),
                (
                    "failure_observed",
                    serde_json::json!({"batch": batch.0, "batch_failed": [test]}),
                ),
                (
                    "flake_target_confirmation_required",
                    serde_json::json!({"batch": batch.0, "tests": [test], "solo_failures": 3}),
                ),
                (
                    "graph_suspect_rank",
                    serde_json::json!({"batch": batch.0, "failed": test, "eliminated_prs": [1]}),
                ),
                (
                    "isolated_test_order",
                    serde_json::json!({"batch": batch.0, "files": files}),
                ),
            ] {
                store
                    .append_journal(&JournalLine {
                        kind: kind.into(),
                        detail,
                    })
                    .unwrap();
            }
            let opts = RunOptions {
                write_mode: RunWriteMode::ShadowSimulate,
                failure_fixture: None,
                failure_workspace: None,
                flake_redispatch: false,
                target_run_limit_secs: None,
                target_recheck_secs: None,
            };
            assert!(finish_tip_run(
                &store,
                &github,
                &ci,
                &engine,
                &opts,
                batch,
                &tip,
                &CiRunId("regular".into()),
                CiStatus::Passed
            )
            .await
            .unwrap()
            .is_empty());
            let events = resume_pending_tip_runs(&store, &github, &ci, &engine, &opts)
                .await
                .unwrap();
            if target_passed && valid_receipt {
                assert!(matches!(
                    events.as_slice(),
                    [EngineEvent::TipValidationComplete { .. }]
                ));
            } else {
                assert_eq!(events, vec![EngineEvent::OrderValidationHeld { batch }]);
                engine.step(events[0].clone()).unwrap();
                let next = crate::ordered_validation::release_due_orders(
                    &store,
                    engine.snapshot(),
                    unix_now(),
                    true,
                )
                .unwrap();
                if target_passed {
                    assert!(next.is_empty());
                } else {
                    assert_eq!(
                        next,
                        vec![EngineEvent::RetryAfterOrderHold {
                            pr: PullRequestId(1)
                        }]
                    );
                }
            }
            server.verify().await;
        }
    }

    #[tokio::test]
    async fn target_status_error_retries_the_same_run_for_each_waiting_batch() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let server = MockServer::start().await;
        let mut config =
            coalesce_connectors::DepotConfig::new("proj", "acme", "queue").with_token("test-token");
        config.api_base = server.uri();
        let depot = DepotConnector::new(config).unwrap();
        let ci = HostCi::Depot(&depot);
        let github = GitHubConnector::new(GitHubConfig {
            api_base: server.uri(),
            token: Some("test-token".into()),
            ..GitHubConfig::new("acme", "queue")
        })
        .unwrap();
        Mock::given(method("GET"))
            .and(path("/repos/acme/queue/git/ref/heads/main"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"object": {"sha": "target-sha"}})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/depot.ci.v1.CIService/DispatchWorkflow"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"runId": "target"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let reads = AtomicUsize::new(0);
        Mock::given(method("POST"))
            .and(path("/depot.ci.v1.CIService/GetRunStatus"))
            .respond_with(move |_: &wiremock::Request| {
                if reads.fetch_add(1, Ordering::Relaxed) < 4 {
                    ResponseTemplate::new(502)
                } else {
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({"status": "cancelled"}))
                }
            })
            .expect(5)
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path());
        store.ensure_dir().unwrap();
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .step(EngineEvent::TargetBranchAdvanced {
                revision: Revision("target-sha".into()),
                force: false,
            })
            .unwrap();
        let opts = RunOptions {
            write_mode: RunWriteMode::Live,
            failure_fixture: None,
            failure_workspace: None,
            flake_redispatch: false,
            target_run_limit_secs: None,
            target_recheck_secs: None,
        };
        assert_eq!(target_run_limit(&opts), 30 * 60);
        let stale = dispatch_run_tip_checks(
            &store,
            &github,
            &ci,
            &engine,
            &opts,
            BatchId(0),
            Revision("old-target".into()),
        )
        .await
        .unwrap();
        assert_eq!(
            stale,
            vec![EngineEvent::TipValidationStale { batch: BatchId(0) }]
        );
        for batch in [BatchId(1), BatchId(1), BatchId(2)] {
            let events = dispatch_run_tip_checks(
                &store,
                &github,
                &ci,
                &engine,
                &opts,
                batch,
                Revision("target-sha".into()),
            )
            .await
            .unwrap();
            assert!(events.is_empty());
        }

        let pending = pending_tip_runs(&store.read_journal().unwrap());
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].started_at, pending[1].started_at);
        for run in pending {
            assert_eq!(run.run, "depot-run-target");
            assert_eq!(run.status_errors, 1);
            assert!(run.retry_at > run.started_at);
        }
        for retry_at in [u64::MAX, 0] {
            store.append_journal(&JournalLine {
                kind: "tip_status_retry".into(),
                detail: serde_json::json!({"run": "depot-run-target", "errors": 1, "retry_at": retry_at}),
            }).unwrap();
            let events = resume_pending_tip_runs(&store, &github, &ci, &engine, &opts)
                .await
                .unwrap();
            if retry_at == 0 {
                assert_eq!(events.len(), 2);
                for (event, batch) in events.into_iter().zip([BatchId(1), BatchId(2)]) {
                    assert!(
                        matches!(event, EngineEvent::TipValidationUnknown { batch: id, .. } if id == batch)
                    );
                }
            } else {
                assert!(events.is_empty());
            }
        }
        assert!(pending_tip_runs(&store.read_journal().unwrap()).is_empty());

        store.append_journal(&JournalLine {
            kind: TIP_RUN_STARTED.into(),
            detail: serde_json::json!({"batch": 3, "run": "expired", "revision": "target-sha", "started_at": 1}),
        }).unwrap();
        let expired = resume_pending_tip_runs(&store, &github, &ci, &engine, &opts)
            .await
            .unwrap();
        assert!(matches!(
            expired.as_slice(),
            [EngineEvent::TipValidationUnknown {
                batch: BatchId(3),
                ..
            }]
        ));
        server.verify().await;
    }

    #[tokio::test]
    async fn held_pr_poll_detects_closed_prs_and_changes_to_the_tested_head() {
        let server = MockServer::start().await;
        let github = GitHubConnector::new(GitHubConfig {
            api_base: server.uri(),
            token: Some("test-token".into()),
            ..GitHubConfig::new("acme", "queue")
        })
        .unwrap();
        for (pr, state, sha) in [(1, "closed", "old"), (2, "open", "new"), (3, "open", "old")] {
            Mock::given(method("GET"))
                .and(path(format!("/repos/acme/queue/pulls/{pr}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "state": state,
                    "head": {"sha": sha},
                })))
                .mount(&server)
                .await;
        }

        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 3,
            ..EngineConfig::default()
        });
        for number in 1..=3 {
            engine
                .step(EngineEvent::Enqueue {
                    pr: PullRequestId(number),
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
        let mut snapshot = engine.snapshot().clone();
        let batch = snapshot.batches[0].id;
        snapshot
            .held_until_target_moves
            .extend((1..=3).map(PullRequestId));
        let engine = Engine::from_snapshot(snapshot);
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path());
        store.ensure_dir().unwrap();
        store.append_journal(&JournalLine {
            kind: "batch_pr_heads".into(),
            detail: serde_json::json!({"batch": batch.0, "heads": {"1": "old", "2": "old", "3": "old"}}),
        }).unwrap();

        assert_eq!(
            held_pull_request_events(&store, &github, &engine)
                .await
                .unwrap(),
            vec![
                EngineEvent::Dequeue {
                    pr: PullRequestId(1),
                    reason: "held pull request closed".into()
                },
                EngineEvent::HeldPullRequestUpdated {
                    pr: PullRequestId(2)
                },
            ]
        );
    }
}
