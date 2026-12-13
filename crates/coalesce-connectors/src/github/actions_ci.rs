//! GitHub Actions as [`CiPort`] (workflow_dispatch + check runs).

use crate::github::client::{CheckRunRow, GitHubClient};
use coalesce_effects::{CiRunId, CiStatus, EffectsError};
use coalesce_engine::Revision;

pub const GHA_RUN_PREFIX: &str = "gha-run-";

pub fn gha_ci_run_id(run_id: u64) -> String {
    format!("{GHA_RUN_PREFIX}{run_id}")
}

pub fn parse_gha_ci_run_id(run: &str) -> Option<u64> {
    run.strip_prefix(GHA_RUN_PREFIX)?.parse().ok()
}

/// Poll check runs on a commit until all complete or timeout.
pub async fn poll_checks_for_sha(
    client: &GitHubClient,
    sha: &str,
) -> Result<CiStatus, EffectsError> {
    for _ in 0..240 {
        let checks: Vec<CheckRunRow> = client.list_check_runs_for_sha(sha).await?;
        if checks.is_empty() {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            continue;
        }
        let any_pending = checks.iter().any(|c| {
            matches!(
                c.status.as_str(),
                "queued" | "in_progress" | "pending" | "waiting"
            )
        });
        if any_pending {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            continue;
        }
        let any_failed = checks.iter().any(|c| {
            c.conclusion.as_deref() == Some("failure")
                || c.conclusion.as_deref() == Some("timed_out")
        });
        if any_failed {
            let name = checks
                .iter()
                .find(|c| c.conclusion.as_deref() == Some("failure"))
                .map(|c| c.name.as_str())
                .unwrap_or("check failed");
            return Ok(CiStatus::Failed {
                reason: name.into(),
            });
        }
        let all_ok = checks.iter().all(|c| {
            matches!(
                c.conclusion.as_deref(),
                Some("success") | Some("skipped") | Some("neutral")
            )
        });
        if all_ok {
            return Ok(CiStatus::Passed);
        }
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
    }
    Ok(CiStatus::Transient {
        reason: "github actions checks timeout".into(),
    })
}

pub async fn suite_state_from_sha(
    client: &GitHubClient,
    sha: &Revision,
) -> Result<coalesce_engine::reconcile::HostSuiteState, EffectsError> {
    let checks: Vec<CheckRunRow> = client.list_check_runs_for_sha(&sha.0).await?;
    if checks.is_empty() {
        return Ok(coalesce_engine::reconcile::HostSuiteState::Pending);
    }
    if checks.iter().any(|c| {
        matches!(
            c.status.as_str(),
            "queued" | "in_progress" | "pending" | "waiting"
        )
    }) {
        return Ok(coalesce_engine::reconcile::HostSuiteState::Pending);
    }
    if checks.iter().any(|c| {
        matches!(
            c.conclusion.as_deref(),
            Some("failure") | Some("timed_out") | Some("cancelled")
        )
    }) {
        return Ok(coalesce_engine::reconcile::HostSuiteState::Failed {
            reason: "github checks failed".into(),
            kind: coalesce_engine::CiFailureKind::Unknown,
        });
    }
    Ok(coalesce_engine::reconcile::HostSuiteState::Passed)
}

pub enum TipCheckOutcome {
    /// No check runs yet.
    Unknown,
    /// Checks still running; do not treat tip as green or red.
    Pending,
    /// Terminal failures on the target tip.
    Failed(Vec<String>),
}

pub async fn tip_check_outcome(
    client: &GitHubClient,
    tip: &Revision,
) -> Result<TipCheckOutcome, EffectsError> {
    let checks = client.list_check_runs_for_sha(&tip.0).await?;
    if checks.is_empty() {
        return Ok(TipCheckOutcome::Unknown);
    }
    if checks.iter().any(|c| {
        matches!(
            c.status.as_str(),
            "queued" | "in_progress" | "pending" | "waiting"
        )
    }) {
        return Ok(TipCheckOutcome::Pending);
    }
    let failed: Vec<String> = checks
        .iter()
        .filter(|c| c.conclusion.as_deref() == Some("failure"))
        .map(|c| c.name.clone())
        .collect();
    if failed.is_empty() {
        return Ok(TipCheckOutcome::Unknown);
    }
    Ok(TipCheckOutcome::Failed(failed))
}

pub async fn tip_failed_check_names(
    client: &GitHubClient,
    tip: &Revision,
) -> Result<Vec<String>, EffectsError> {
    match tip_check_outcome(client, tip).await? {
        TipCheckOutcome::Failed(names) => Ok(names),
        TipCheckOutcome::Unknown | TipCheckOutcome::Pending => Ok(Vec::new()),
    }
}

pub async fn resolve_workflow_run_id(
    client: &GitHubClient,
    branch: &str,
) -> Result<CiRunId, EffectsError> {
    for _ in 0..30 {
        if let Some(id) = client.latest_workflow_run_id_for_branch(branch).await? {
            return Ok(CiRunId(gha_ci_run_id(id)));
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    Err(EffectsError::Ci(
        "workflow run not found after dispatch".into(),
    ))
}
