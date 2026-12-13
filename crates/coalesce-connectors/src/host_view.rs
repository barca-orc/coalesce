//! Build [`HostReconcileView`] from live connector reads (shadow-run #4 wiring).

use crate::depot::{
    ci_run_id, map_terminal_run_status, parse_ci_run_id, DepotConnector, ListRunsRow,
    RunStatusResponse,
};
use crate::failure_observation::observed_from_depot_jobs;
use crate::github::{GitHubConfig, GitHubConnector, ObserveBatchRefMode};
use coalesce_effects::EffectsError;
use coalesce_effects::{CiLogPort, CiRunId};
use coalesce_engine::reconcile::{HostBatchRun, HostReconcileView, HostSuiteState};
use coalesce_engine::PullRequestId;
use coalesce_engine::{BatchId, BatchStatus, EngineSnapshot, Revision};
use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CiRunJournalHint {
    pub batch: u32,
    pub run: String,
}

/// Tip + armed queue from GitHub; batch runs from snapshot + Depot poll when configured.
pub async fn host_reconcile_view_from_github(
    github: &GitHubConnector,
) -> Result<HostReconcileView, EffectsError> {
    let branch_tip = github.target_branch_tip().await?;
    let armed = github.list_armed_pull_requests().await?;
    Ok(HostReconcileView {
        branch_tip,
        armed_pull_requests: armed.into_iter().map(|a| a.armed).collect(),
        batch_runs: Vec::new(),
        merged_pull_requests: Vec::new(),
        tip_failed_tests: Vec::new(),
    })
}

pub fn shadow_scored_depot_run_ids(
    details: &[serde_json::Value],
) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    for detail in details {
        for key in ["run_id", "depot_run_id"] {
            if let Some(run) = detail.get(key).and_then(|v| v.as_str()) {
                out.insert(run.to_string());
            }
        }
    }
    out
}

pub fn ci_run_hints_from_journal_lines(lines: &[serde_json::Value]) -> Vec<CiRunJournalHint> {
    let mut by_batch: std::collections::BTreeMap<u32, String> = std::collections::BTreeMap::new();
    for detail in lines {
        if detail.get("batch").is_none() || detail.get("run").is_none() {
            continue;
        }
        let batch = detail["batch"].as_u64().unwrap_or(0) as u32;
        let run = detail["run"].as_str().unwrap_or_default().to_string();
        by_batch.insert(batch, run);
    }
    by_batch
        .into_iter()
        .map(|(batch, run)| CiRunJournalHint { batch, run })
        .collect()
}

fn host_suite_from_depot_run(resp: &RunStatusResponse) -> HostSuiteState {
    if map_terminal_run_status(resp).is_none() {
        return HostSuiteState::Pending;
    }
    if resp
        .workflows
        .iter()
        .flat_map(|w| w.jobs.iter())
        .any(|j| j.status == "failed")
        || resp.status == "failed"
    {
        return HostSuiteState::Failed {
            reason: "depot ci failed".into(),
            kind: coalesce_engine::CiFailureKind::Unknown,
        };
    }
    if resp.status == "cancelled" {
        return HostSuiteState::Failed {
            reason: "depot ci cancelled".into(),
            kind: coalesce_engine::CiFailureKind::Unknown,
        };
    }
    HostSuiteState::Passed
}

fn batch_branch_ref(batch_ref_prefix: &str, batch_id: u32) -> String {
    format!("refs/heads/{batch_ref_prefix}{batch_id}")
}

/// Legacy batch-queue refs like `refs/heads/batch-queue/batch-801-802`.
pub fn parse_prs_from_batch_ref(
    ref_full: &str,
    batch_ref_prefix: &str,
) -> Option<Vec<PullRequestId>> {
    let head = format!("refs/heads/{batch_ref_prefix}");
    let suffix = ref_full.strip_prefix(&head)?;
    if suffix.is_empty() {
        return None;
    }
    let prs: Vec<PullRequestId> = suffix
        .split('-')
        .filter_map(|s| s.parse::<u64>().ok())
        .map(PullRequestId)
        .collect();
    if prs.is_empty() {
        None
    } else {
        Some(prs)
    }
}

fn pick_depot_run_row<'a>(
    batch_id: u32,
    batch_ref_prefix: &str,
    revision: Option<&Revision>,
    mode: ObserveBatchRefMode,
    rows: &'a [ListRunsRow],
    scored_run_ids: &std::collections::BTreeSet<String>,
) -> Option<&'a ListRunsRow> {
    let sha = revision.map(|r| r.0.as_str()).filter(|s| !s.is_empty());
    let prefix = format!("refs/heads/{batch_ref_prefix}");
    match mode {
        ObserveBatchRefMode::ExactBatchId => revision
            .and_then(|rev| pick_run_for_batch(batch_id, batch_ref_prefix, rev, rows))
            .or_else(|| {
                let want_ref = batch_branch_ref(batch_ref_prefix, batch_id);
                rows.iter().find(|row| row.r#ref == want_ref)
            }),
        ObserveBatchRefMode::PrefixAndSha | ObserveBatchRefMode::MergeCommitPrs => {
            rows.iter().find(|row| {
                !scored_run_ids.contains(&row.run_id)
                    && row.r#ref.starts_with(&prefix)
                    && sha.is_none_or(|want| row.sha == want)
            })
        }
        ObserveBatchRefMode::PrSuffix => rows.iter().find(|row| {
            !scored_run_ids.contains(&row.run_id)
                && parse_prs_from_batch_ref(&row.r#ref, batch_ref_prefix).is_some()
                && sha.is_none_or(|want| row.sha == want)
        }),
    }
}

fn depot_api_run_id(run: &str) -> &str {
    parse_ci_run_id(run).unwrap_or(run)
}

fn storage_ci_run_id(run: &str) -> String {
    if run.starts_with("depot-run-") || run.starts_with("gha-run-") {
        run.to_string()
    } else {
        ci_run_id(run)
    }
}

fn target_branch_ref(target_branch: &str) -> String {
    format!("refs/heads/{target_branch}")
}

/// Latest finished Depot suite on the target branch at `tip` (exact ref + SHA).
pub async fn tip_failed_tests_for_target(
    depot: &DepotConnector,
    target_branch: &str,
    tip: &Revision,
) -> Result<Vec<String>, EffectsError> {
    if tip.0.is_empty() {
        return Ok(Vec::new());
    }
    let want_ref = target_branch_ref(target_branch);
    let listed = depot.list_runs_for_repo(Some(tip.0.as_str())).await?;
    let Some(row) = listed
        .runs
        .iter()
        .find(|r| r.r#ref == want_ref && r.sha == tip.0)
    else {
        return Ok(Vec::new());
    };
    let status = depot.client_run_status(&row.run_id).await?;
    let failed = matches!(map_terminal_run_status(&status), Some(Err(_)))
        || status
            .workflows
            .iter()
            .flat_map(|w| w.jobs.iter())
            .any(|j| j.status == "failed");
    if !failed {
        return Ok(Vec::new());
    }
    let run = CiRunId(ci_run_id(&row.run_id));
    let jobs = depot.per_job_results(&run).await?;
    let log_text = depot
        .fetch_run_log(&run)
        .await
        .map(|l| l.text)
        .unwrap_or_default();
    let observed = observed_from_depot_jobs(&jobs, &log_text);
    Ok(observed.batch_failed)
}

/// Match a Depot run only when batch branch ref and commit SHA both match exactly.
pub(crate) fn pick_run_for_batch<'a>(
    batch_id: u32,
    batch_ref_prefix: &str,
    revision: &Revision,
    rows: &'a [ListRunsRow],
) -> Option<&'a ListRunsRow> {
    let want_ref = batch_branch_ref(batch_ref_prefix, batch_id);
    let sha = revision.0.as_str();
    if sha.is_empty() {
        return None;
    }
    rows.iter()
        .find(|row| row.r#ref == want_ref && row.sha == sha)
}

async fn resolve_depot_run_id(
    batch_id: u32,
    revision: Option<&Revision>,
    batch_ref_prefix: &str,
    ref_mode: ObserveBatchRefMode,
    depot: &DepotConnector,
    journal_hints: &[CiRunJournalHint],
    scored_run_ids: &std::collections::BTreeSet<String>,
) -> Result<Option<String>, EffectsError> {
    if let Some(hint) = journal_hints.iter().find(|h| h.batch == batch_id) {
        if let Some(id) = parse_ci_run_id(&hint.run) {
            return Ok(Some(id.to_string()));
        }
    }
    let listed = if let Some(revision) = revision.filter(|r| !r.0.is_empty()) {
        depot.list_runs_for_repo(Some(revision.0.as_str())).await?
    } else {
        depot.list_runs_for_repo(None).await?
    };
    Ok(pick_depot_run_row(
        batch_id,
        batch_ref_prefix,
        revision,
        ref_mode,
        &listed.runs,
        scored_run_ids,
    )
    .map(|r| r.run_id.clone()))
}

/// Poll Depot for each in-flight engine batch (batch branch + revision SHA).
pub async fn depot_batch_runs_for_snapshot(
    snapshot: &EngineSnapshot,
    batch_ref_prefix: &str,
    journal_hints: &[CiRunJournalHint],
    depot: &DepotConnector,
    ref_mode: ObserveBatchRefMode,
    github: &GitHubConnector,
    scored_run_ids: &std::collections::BTreeSet<String>,
) -> Result<Vec<HostBatchRun>, EffectsError> {
    let mut runs = Vec::new();
    for batch_row in &snapshot.batches {
        let testing = matches!(batch_row.status, BatchStatus::Testing { .. });
        let forming = matches!(batch_row.status, BatchStatus::Forming);
        if !testing && !forming {
            continue;
        }
        let revision = match &batch_row.status {
            BatchStatus::Testing { revision } => Some(revision.clone()),
            _ => None,
        };
        let mut pull_requests = batch_row.pull_requests.clone();
        let mut revision = revision;
        if revision.as_ref().is_none_or(|r| r.0.is_empty()) {
            if let Ok(listed) = depot.list_runs_for_repo(None).await {
                if let Some(row) = pick_depot_run_row(
                    batch_row.id.0,
                    batch_ref_prefix,
                    None,
                    ref_mode,
                    &listed.runs,
                    scored_run_ids,
                ) {
                    if !row.sha.is_empty() {
                        revision = Some(Revision(row.sha.clone()));
                    }
                }
            }
        }
        let depot_run_id = resolve_depot_run_id(
            batch_row.id.0,
            revision.as_ref(),
            batch_ref_prefix,
            ref_mode,
            depot,
            journal_hints,
            scored_run_ids,
        )
        .await?;
        let mut observe_external_prs = false;
        if let Ok(listed) = depot
            .list_runs_for_repo(revision.as_ref().map(|r| r.0.as_str()))
            .await
        {
            if let Some(row) = pick_depot_run_row(
                batch_row.id.0,
                batch_ref_prefix,
                revision.as_ref(),
                ref_mode,
                &listed.runs,
                scored_run_ids,
            ) {
                match ref_mode {
                    ObserveBatchRefMode::PrSuffix => {
                        if let Some(observed) =
                            parse_prs_from_batch_ref(&row.r#ref, batch_ref_prefix)
                        {
                            pull_requests = observed;
                        }
                    }
                    ObserveBatchRefMode::MergeCommitPrs | ObserveBatchRefMode::PrefixAndSha => {
                        if let Ok(from_branch) =
                            github.pull_requests_on_branch_ref(&row.r#ref).await
                        {
                            if !from_branch.is_empty() {
                                pull_requests = from_branch;
                                observe_external_prs = true;
                            }
                        }
                    }
                    ObserveBatchRefMode::ExactBatchId => {}
                }
            }
        }
        let suite = if let Some(ref run_id) = depot_run_id {
            let status = depot
                .client_run_status(depot_api_run_id(run_id))
                .await
                .unwrap_or_else(|_| RunStatusResponse {
                    status: "running".into(),
                    workflows: vec![],
                });
            host_suite_from_depot_run(&status)
        } else {
            HostSuiteState::Pending
        };
        let depot_run_id = depot_run_id.map(|id| storage_ci_run_id(&id));
        runs.push(HostBatchRun {
            batch: batch_row.id,
            pull_requests,
            revision,
            suite,
            depot_run_id,
            observe_external_prs,
        });
    }
    Ok(runs)
}

#[allow(clippy::too_many_arguments)]
pub async fn host_reconcile_view_with_depot(
    github: &GitHubConnector,
    github_cfg: &GitHubConfig,
    snapshot: Option<&EngineSnapshot>,
    journal_ci_started_details: &[serde_json::Value],
    shadow_scored_details: &[serde_json::Value],
    depot: &DepotConnector,
    batch_ref_prefix: &str,
    ref_mode: ObserveBatchRefMode,
) -> Result<HostReconcileView, EffectsError> {
    let mut view = host_reconcile_view_from_github(github).await?;
    if let Some(snap) = snapshot {
        let hints = ci_run_hints_from_journal_lines(journal_ci_started_details);
        let scored = shadow_scored_depot_run_ids(shadow_scored_details);
        view.batch_runs = depot_batch_runs_for_snapshot(
            snap,
            batch_ref_prefix,
            &hints,
            depot,
            ref_mode,
            github,
            &scored,
        )
        .await?;
    }
    view.tip_failed_tests =
        tip_failed_tests_for_target(depot, &github_cfg.target_branch, &view.branch_tip).await?;
    Ok(view)
}

/// Map [`BatchId`] to the live Depot run id from a synced host view.
pub fn depot_run_id_for_batch(host: &HostReconcileView, batch: BatchId) -> Option<String> {
    host.batch_runs
        .iter()
        .find(|r| r.batch == batch)
        .and_then(|r| r.depot_run_id.clone())
}

/// Normalize to engine [`CiRunId`] storage form (`depot-run-…`).
pub fn ci_run_id_from_depot_host(host: &HostReconcileView, batch: BatchId) -> Option<String> {
    ci_run_id_from_host(host, batch)
}

/// Live CI run id for a batch (Depot run id or `gha-run-…` in `depot_run_id` field).
pub fn ci_run_id_from_host(host: &HostReconcileView, batch: BatchId) -> Option<String> {
    host.batch_runs
        .iter()
        .find(|r| r.batch == batch)
        .and_then(|r| r.depot_run_id.clone())
}

pub async fn github_actions_batch_runs_for_snapshot(
    snapshot: &EngineSnapshot,
    batch_ref_prefix: &str,
    journal_hints: &[CiRunJournalHint],
    github: &GitHubConnector,
) -> Result<Vec<HostBatchRun>, EffectsError> {
    use crate::github::actions_ci::suite_state_from_sha;

    let mut runs = Vec::new();
    for batch_row in &snapshot.batches {
        let testing = matches!(batch_row.status, BatchStatus::Testing { .. });
        let forming = matches!(batch_row.status, BatchStatus::Forming);
        if !testing && !forming {
            continue;
        }
        let revision = match &batch_row.status {
            BatchStatus::Testing { revision } => Some(revision.clone()),
            _ => None,
        };
        let pull_requests = batch_row.pull_requests.clone();
        let depot_run_id = journal_hints
            .iter()
            .find(|h| h.batch == batch_row.id.0)
            .map(|h| storage_ci_run_id(&h.run));
        let suite = if let Some(ref rev) = revision {
            suite_state_from_sha(github.client(), rev).await?
        } else {
            HostSuiteState::Pending
        };
        let _ = batch_ref_prefix;
        runs.push(HostBatchRun {
            batch: batch_row.id,
            pull_requests,
            revision,
            suite,
            depot_run_id,
            observe_external_prs: false,
        });
    }
    Ok(runs)
}

pub async fn host_reconcile_view_with_github_actions(
    github: &GitHubConnector,
    github_cfg: &GitHubConfig,
    snapshot: Option<&EngineSnapshot>,
    journal_ci_started_details: &[serde_json::Value],
) -> Result<HostReconcileView, EffectsError> {
    use crate::github::actions_ci::tip_failed_check_names;

    let mut view = host_reconcile_view_from_github(github).await?;
    if let Some(snap) = snapshot {
        let hints = ci_run_hints_from_journal_lines(journal_ci_started_details);
        view.batch_runs = github_actions_batch_runs_for_snapshot(
            snap,
            github_cfg.batch_ref_prefix.as_str(),
            &hints,
            github,
        )
        .await?;
    }
    view.tip_failed_tests = tip_failed_check_names(github.client(), &view.branch_tip).await?;
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(run_id: &str, r#ref: &str, sha: &str) -> ListRunsRow {
        ListRunsRow {
            run_id: run_id.into(),
            repo: "acme/api".into(),
            r#ref: r#ref.into(),
            sha: sha.into(),
            status: "finished".into(),
        }
    }

    #[test]
    fn pick_run_requires_exact_ref_and_sha() {
        let rows = vec![row(
            "run_a",
            "refs/heads/coalesce/batch-0",
            "abc123deadbeef",
        )];
        let rev = Revision("abc123deadbeef".into());
        assert_eq!(
            pick_run_for_batch(0, "coalesce/batch-", &rev, &rows).map(|r| r.run_id.as_str()),
            Some("run_a")
        );
        let wrong_sha = Revision("00000000000000".into());
        assert!(pick_run_for_batch(0, "coalesce/batch-", &wrong_sha, &rows).is_none());
    }

    #[test]
    fn batch_one_does_not_match_batch_twelve_ref() {
        let rows = vec![row(
            "run_12",
            "refs/heads/coalesce/batch-12",
            "sha_twelve_only",
        )];
        let rev = Revision("sha_twelve_only".into());
        assert!(pick_run_for_batch(1, "coalesce/batch-", &rev, &rows).is_none());
    }

    #[test]
    fn parse_prs_from_legacy_batch_ref_suffix() {
        let prs = super::parse_prs_from_batch_ref(
            "refs/heads/batch-queue/batch-801-802",
            "batch-queue/batch-",
        )
        .expect("prs");
        assert_eq!(prs.len(), 2);
        assert_eq!(prs[0].0, 801);
    }

    #[test]
    fn empty_sha_never_matches() {
        let rows = vec![row("run_x", "refs/heads/coalesce/batch-0", "abc")];
        let rev = Revision(String::new());
        assert!(pick_run_for_batch(0, "coalesce/batch-", &rev, &rows).is_none());
    }
}
