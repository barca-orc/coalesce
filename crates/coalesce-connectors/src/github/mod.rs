//! GitHub: VCS, Actions CI, PR metadata, and workflow logs.

pub mod actions_ci;
mod client;
mod config;
mod retry;

pub use actions_ci::TipCheckOutcome;
pub use config::{GitHubConfig, ObserveBatchRefMode};

use async_trait::async_trait;
use client::GitHubClient as Api;
use coalesce_effects::{
    BoxFuture, CiLogPort, CiPort, CiRunId, CiStatus, EffectsError, MergeRefSpec, NotifyPort,
    PullRequestDiff, PullRequestHead, PullRequestPort, RawCiLog, VcsPort,
};
use coalesce_engine::reconcile::HostArmedPullRequest;
use coalesce_engine::QueueItemStatus;
use coalesce_engine::{BatchId, EngineSnapshot, PullRequestId, Revision};
use coalesce_parser::ChangedFiles;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

fn merge_heads_is_conflict(err: &EffectsError) -> bool {
    let msg = err.to_string();
    msg.contains("409") || msg.contains("409 Conflict")
}

/// Pull request suitable for [`HostReconcileView::armed_pull_requests`].
#[derive(Clone, Debug)]
pub struct GitHubArmedPullRequest {
    pub armed: HostArmedPullRequest,
    pub head_sha: Revision,
    pub checks_green: bool,
}

#[derive(Clone)]
pub struct GitHubConnector {
    config: GitHubConfig,
    client: Arc<Api>,
}

impl GitHubConnector {
    pub async fn failed_ci_jobs(&self, run: &CiRunId) -> Result<Vec<String>, EffectsError> {
        let id = actions_ci::parse_gha_ci_run_id(&run.0)
            .ok_or_else(|| EffectsError::Ci("bad gha run id".into()))?;
        Ok(self
            .client
            .workflow_jobs(id)
            .await?
            .into_iter()
            .filter(|job| matches!(job.conclusion.as_deref(), Some("failure" | "timed_out")))
            .map(|job| job.name)
            .collect())
    }

    pub fn new(config: GitHubConfig) -> Result<Self, EffectsError> {
        Ok(Self {
            client: Arc::new(Api::new(config.clone())?),
            config,
        })
    }

    /// Includes previous paths for renames. A capped file list is insufficient for CI selection.
    pub async fn scoped_ci_change_paths(
        &self,
        pr: PullRequestId,
    ) -> Result<Vec<PathBuf>, EffectsError> {
        let files = self.client.pull_files(pr.0).await?;
        if files.len() >= 2000 {
            return Err(EffectsError::Ci("PR file list may be incomplete".into()));
        }
        Ok(files
            .into_iter()
            .flat_map(|file| std::iter::once(file.filename).chain(file.previous_filename))
            .map(PathBuf::from)
            .collect())
    }

    pub fn config(&self) -> &GitHubConfig {
        &self.config
    }

    pub async fn pull_head_sha(&self, pr: PullRequestId) -> Result<Revision, EffectsError> {
        self.client.pull_head_sha(pr.0).await
    }

    pub async fn pull_state_and_head(
        &self,
        pr: PullRequestId,
    ) -> Result<(bool, bool, Revision), EffectsError> {
        self.client.pull_state_and_head(pr.0).await
    }

    pub async fn pull_merged_on_target(&self, pr: PullRequestId) -> Result<bool, EffectsError> {
        self.client.pull_merged_on_target(pr.0).await
    }

    pub async fn pull_request_armed(&self, pr: PullRequestId) -> Result<bool, EffectsError> {
        self.client.pull_request_armed(pr.0).await
    }

    pub async fn pull_requests_on_branch_ref(
        &self,
        ref_full: &str,
    ) -> Result<Vec<PullRequestId>, EffectsError> {
        Ok(self
            .client
            .pull_requests_on_branch_ref(ref_full)
            .await?
            .into_iter()
            .map(PullRequestId)
            .collect())
    }

    pub(crate) fn client(&self) -> &Api {
        &self.client
    }

    pub async fn target_branch_tip(&self) -> Result<Revision, EffectsError> {
        self.client.target_branch_tip().await
    }

    pub async fn tip_check_outcome(
        &self,
        tip: &Revision,
    ) -> Result<actions_ci::TipCheckOutcome, EffectsError> {
        actions_ci::tip_check_outcome(self.client(), tip).await
    }

    /// PRs the engine still tracks as landing but GitHub already merged into the target branch.
    pub async fn merged_pull_requests_for_snapshot(
        &self,
        snapshot: &EngineSnapshot,
    ) -> Result<Vec<PullRequestId>, EffectsError> {
        let mut candidates: BTreeSet<u64> =
            snapshot.land_merge_pending.iter().map(|p| p.0).collect();
        for item in &snapshot.queue {
            if matches!(
                item.status,
                QueueItemStatus::ReadyToLand { .. } | QueueItemStatus::ReadyToMerge
            ) {
                candidates.insert(item.pr.0);
            }
        }
        let mut merged = Vec::new();
        for pr in candidates {
            if self.client.pull_merged_on_target(pr).await? {
                merged.push(PullRequestId(pr));
            }
        }
        merged.sort_by_key(|p| p.0);
        Ok(merged)
    }

    pub async fn list_armed_pull_requests(
        &self,
    ) -> Result<Vec<GitHubArmedPullRequest>, EffectsError> {
        let mut out = Vec::new();
        let rows = self.client.list_open_pulls().await?;
        let armed_numbers: BTreeSet<_> = rows.iter().map(|row| row.number).collect();
        for row in rows {
            let pr = PullRequestId(row.number);
            let head_sha = self.client.pull_head_sha(row.number).await?;
            let checks_green = self
                .client
                .combined_status_ok(head_sha.0.as_str())
                .await
                .unwrap_or(false);
            let prerequisites_met = row.mergeable_state.as_deref() != Some("dirty");
            let declared: BTreeSet<_> = row
                .body
                .as_deref()
                .unwrap_or_default()
                .lines()
                .filter_map(|line| line.trim().strip_prefix("Depends-On:"))
                .filter_map(|value| value.trim().strip_prefix('#'))
                .filter_map(|number| number.parse::<u64>().ok())
                .filter(|number| *number != 0 && *number != pr.0)
                .collect();
            let mut depends_on = Vec::new();
            for number in declared {
                if armed_numbers.contains(&number)
                    || !self
                        .client
                        .pull_merged_on_target(number)
                        .await
                        .unwrap_or(false)
                {
                    depends_on.push(PullRequestId(number));
                }
            }
            out.push(GitHubArmedPullRequest {
                armed: HostArmedPullRequest {
                    pr,
                    priority: 0,
                    lane: String::new(),
                    integration_deferred: false,
                    prerequisites_met,
                    depends_on,
                    arm_generation: 0,
                },
                head_sha,
                checks_green,
            });
        }
        out.sort_by_key(|a| a.armed.pr.0);
        Ok(out)
    }

    pub async fn post_rejection_comment(
        &self,
        pr: PullRequestId,
        reason: &str,
    ) -> Result<(), EffectsError> {
        self.client
            .post_issue_comment(pr.0, &format!("**Merge queue:** rejected — {reason}"))
            .await
    }

    pub async fn post_flake_comment(
        &self,
        pr: PullRequestId,
        tests: &[String],
    ) -> Result<(), EffectsError> {
        let names = tests
            .iter()
            .map(|name| {
                format!(
                    "`{}`",
                    name.replace('`', "'").replace(char::is_control, " ")
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        self.client
            .post_issue_comment(
                pr.0,
                &format!("**Merge queue:** CI flagged {names} for flake verification."),
            )
            .await
    }

    pub async fn trigger_tip_check(&self, revision: Revision) -> Result<CiRunId, EffectsError> {
        self.trigger_tip_workflow(self.ci_workflow_file()?, revision, None)
            .await
    }

    pub async fn file_exists_on_target(&self, path: &str) -> Result<bool, EffectsError> {
        self.client.file_exists_on_target(path).await
    }

    pub async fn trigger_ordered_tip_check(
        &self,
        revision: Revision,
        order: &str,
    ) -> Result<Option<CiRunId>, EffectsError> {
        let Some(workflow) = self.config.ordered_ci_workflow.as_deref() else {
            return Ok(None);
        };
        self.trigger_ordered_workflow(workflow, revision, order)
            .await
            .map(Some)
    }

    pub async fn trigger_ordered_workflow(
        &self,
        workflow: &str,
        revision: Revision,
        order: &str,
    ) -> Result<CiRunId, EffectsError> {
        self.trigger_tip_workflow(workflow, revision, Some(order))
            .await
    }

    async fn trigger_tip_workflow(
        &self,
        workflow: &str,
        revision: Revision,
        order: Option<&str>,
    ) -> Result<CiRunId, EffectsError> {
        let branch = &self.config.target_branch;
        if self.client.target_branch_tip().await? != revision {
            return Err(EffectsError::Ci(
                "target branch moved before CI dispatch".into(),
            ));
        }
        self.dispatch_fresh_workflow(
            workflow,
            branch,
            &revision,
            order.map(|value| ("coalesce_test_order", value)),
        )
        .await
    }

    pub async fn scoped_receipt_log(
        &self,
        run: &CiRunId,
        key: &str,
    ) -> Result<String, EffectsError> {
        let id = actions_ci::parse_gha_ci_run_id(&run.0)
            .ok_or_else(|| EffectsError::Ci("bad scoped run id".into()))?;
        let jobs = self.client.workflow_jobs(id).await?;
        let mut matching = jobs.iter().filter(|job| job.name == key);
        let Some(job) = matching
            .next()
            .filter(|job| job.conclusion.as_deref() == Some("success"))
        else {
            return Ok(String::new());
        };
        if matching.next().is_some() {
            return Ok(String::new());
        }
        self.client.workflow_job_log_excerpt(job).await
    }

    pub async fn trigger_scoped_probe(
        &self,
        batch: BatchId,
        revision: &Revision,
        workflow: &str,
        checks: &str,
    ) -> Result<CiRunId, EffectsError> {
        self.dispatch_fresh_workflow(
            workflow,
            &self.batch_ref_name(batch),
            revision,
            Some(("coalesce_checks", checks)),
        )
        .await
    }

    async fn dispatch_fresh_workflow(
        &self,
        workflow: &str,
        branch: &str,
        revision: &Revision,
        input: Option<(&str, &str)>,
    ) -> Result<CiRunId, EffectsError> {
        let previous = self
            .client
            .dispatched_workflow_runs_at_head(workflow, branch, revision)
            .await?;
        self.client
            .dispatch_actions_workflow(workflow, branch, input)
            .await?;
        for _ in 0..30 {
            let runs = self
                .client
                .dispatched_workflow_runs_at_head(workflow, branch, revision)
                .await?;
            if let Some(id) = runs.into_iter().find(|id| !previous.contains(id)) {
                return Ok(CiRunId(actions_ci::gha_ci_run_id(id)));
            }
            if branch == self.config.target_branch
                && self.client.target_branch_tip().await? != *revision
            {
                return Err(EffectsError::Ci(
                    "target branch moved during CI dispatch".into(),
                ));
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        Err(EffectsError::Ci(
            "workflow run not found at the tested revision after dispatch".into(),
        ))
    }

    pub fn poll_target_until_complete(
        &self,
        run: &CiRunId,
    ) -> BoxFuture<'_, Result<CiStatus, EffectsError>> {
        self.poll_workflow_run(run, false)
    }

    fn poll_workflow_run(
        &self,
        run: &CiRunId,
        allow_other_checks: bool,
    ) -> BoxFuture<'_, Result<CiStatus, EffectsError>> {
        let client = Arc::clone(&self.client);
        let run_key = run.0.clone();
        Box::pin(async move {
            let Some(run_id) = actions_ci::parse_gha_ci_run_id(&run_key) else {
                return Err(EffectsError::Ci("bad gha run id".into()));
            };
            for _ in 0..240 {
                #[derive(serde::Deserialize)]
                struct RunSnap {
                    status: String,
                    conclusion: Option<String>,
                    head_sha: String,
                }
                let snap: RunSnap = client.get_json(&format!("/actions/runs/{run_id}")).await?;
                if snap.status == "completed" {
                    return match snap.conclusion.as_deref() {
                        Some("success") => Ok(CiStatus::Passed),
                        Some("cancelled") => Ok(CiStatus::Cancelled {
                            reason: "workflow cancelled".into(),
                        }),
                        Some("failure") | Some("timed_out") => Ok(CiStatus::Failed {
                            reason: format!("workflow {}", snap.conclusion.unwrap_or_default()),
                        }),
                        _ if allow_other_checks => {
                            actions_ci::poll_checks_for_sha(&client, &snap.head_sha).await
                        }
                        _ => Ok(CiStatus::Cancelled {
                            reason: "target workflow gave no definitive result".into(),
                        }),
                    };
                }
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            }
            Ok(CiStatus::Transient {
                reason: "workflow run timeout".into(),
            })
        })
    }

    fn batch_ref_name(&self, batch: BatchId) -> String {
        format!("{}{}", self.config.batch_ref_prefix, batch.0)
    }

    fn ci_workflow_file(&self) -> Result<&str, EffectsError> {
        self.config
            .ci_workflow
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                EffectsError::Ci(
                    "GitHub Actions CI requires GitHubConfig::ci_workflow (e.g. coalesce-merge-queue-ci.yml)"
                        .into(),
                )
            })
    }
}

#[async_trait]
impl VcsPort for GitHubConnector {
    async fn create_speculative_merge(&self, spec: MergeRefSpec) -> Result<Revision, EffectsError> {
        let ref_name = self.batch_ref_name(spec.batch);
        self.client
            .create_branch_ref(&ref_name, spec.base_revision.0.as_str())
            .await?;
        let mut heads = Vec::with_capacity(spec.pull_requests.len());
        for pr in &spec.pull_requests {
            let head = self.client.pull_head_sha(pr.0).await?;
            heads.push((*pr, head));
        }
        let mut tip = spec.base_revision;
        for (pr, head) in heads {
            match self
                .client
                .merge_heads_into_ref(&ref_name, head.0.as_str())
                .await
            {
                Ok(merged) => tip = merged,
                Err(e) if merge_heads_is_conflict(&e) => {
                    return Err(EffectsError::Vcs(format!(
                        "COALESCE_TREE_CONFLICT:{}:{e}",
                        pr.0
                    )));
                }
                Err(e) => return Err(e),
            }
        }
        Ok(tip)
    }

    async fn merge_pull_request(
        &self,
        pr: PullRequestId,
        expected_revision: Option<&Revision>,
    ) -> Result<(), EffectsError> {
        let head = self.client.pull_head_sha(pr.0).await?;
        let merge_sha = match expected_revision {
            Some(expected) if head.0 == expected.0 => expected.0.as_str(),
            Some(expected) => {
                return Err(EffectsError::Vcs(format!(
                    "PR {} head moved since batch test (tested {}, current {})",
                    pr.0, expected.0, head.0
                )));
            }
            None => head.0.as_str(),
        };
        self.client.merge_pull(pr.0, Some(merge_sha)).await?;
        let _ = self
            .client
            .create_commit_status(
                merge_sha,
                &self.config.tested_status_context,
                "Tested by coalesce merge queue",
                "success",
            )
            .await;
        Ok(())
    }

    fn fetch_pull_request_head(
        &self,
        pr: PullRequestId,
    ) -> BoxFuture<'_, Result<PullRequestHead, EffectsError>> {
        let client = Arc::clone(&self.client);
        Box::pin(async move {
            let revision = client.pull_head_sha(pr.0).await?;
            Ok(PullRequestHead { pr, revision })
        })
    }
}

#[async_trait]
impl CiPort for GitHubConnector {
    async fn trigger_batch(
        &self,
        batch: BatchId,
        revision: Revision,
    ) -> Result<CiRunId, EffectsError> {
        let workflow = self.ci_workflow_file()?;
        let branch = self.batch_ref_name(batch);
        self.dispatch_fresh_workflow(workflow, &branch, &revision, None)
            .await
    }

    fn poll_until_complete(&self, run: &CiRunId) -> BoxFuture<'_, Result<CiStatus, EffectsError>> {
        self.poll_workflow_run(run, true)
    }
}

#[async_trait]
impl CiLogPort for GitHubConnector {
    async fn fetch_run_log(&self, run: &CiRunId) -> Result<RawCiLog, EffectsError> {
        let run_id = actions_ci::parse_gha_ci_run_id(&run.0)
            .ok_or_else(|| EffectsError::Ci("bad gha run id".into()))?;
        let text = self.client.workflow_run_log_excerpt(run_id).await?;
        Ok(RawCiLog { text })
    }
}

#[async_trait]
impl PullRequestPort for GitHubConnector {
    fn changed_files(
        &self,
        pr: PullRequestId,
    ) -> BoxFuture<'_, Result<ChangedFiles, EffectsError>> {
        let client = Arc::clone(&self.client);
        Box::pin(async move {
            let files = client.pull_files(pr.0).await?;
            Ok(ChangedFiles::from_paths(
                files.into_iter().map(|file| PathBuf::from(file.filename)),
            ))
        })
    }

    fn diff(&self, pr: PullRequestId) -> BoxFuture<'_, Result<PullRequestDiff, EffectsError>> {
        Box::pin(async move {
            let files = self.client.pull_files(pr.0).await?;
            let changed_files =
                ChangedFiles::from_paths(files.iter().map(|file| PathBuf::from(&file.filename)));
            let patches = files
                .into_iter()
                .filter_map(|file| {
                    file.patch
                        .map(|patch| (PathBuf::from(file.filename), patch))
                })
                .collect();
            Ok(PullRequestDiff {
                pr,
                changed_files,
                patches,
            })
        })
    }
}

#[async_trait]
impl NotifyPort for GitHubConnector {
    async fn queue_evicted(&self, pr: PullRequestId, reason: &str) -> Result<(), EffectsError> {
        if self.config.disarm_auto_merge_on_evict {
            let _ = self.client.disable_auto_merge(pr.0).await;
        }
        self.post_rejection_comment(pr, reason).await
    }

    async fn queue_message(&self, pr: PullRequestId, reason: &str) -> Result<(), EffectsError> {
        self.client
            .post_issue_comment(pr.0, &format!("**Merge queue:** {reason}"))
            .await
    }
}
