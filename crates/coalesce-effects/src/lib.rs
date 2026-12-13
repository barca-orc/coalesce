//! **Effects** are host integrations behind small async ports.
//!
//! Implementations (GitHub, GitLab, Depot, Buildkite, …) live in separate crates
//! so the engine and tests stay free of network I/O.

mod attribution_build;
mod attribution_evidence;
mod ci;
mod ci_log;
mod ci_outcome;
mod error;
mod notify;
mod pull_request;
mod vcs;

pub use attribution_build::{
    build_failure_attribution, FailureAttributionBundle, FailureAttributionInput,
};
pub use attribution_evidence::evidence_from_failed_targets;
pub use ci::{CiPort, CiRunId, CiStatus};
pub use ci_log::{CiLogPort, RawCiLog};
pub use ci_outcome::{ci_failure_events, BatchFailureContext};
pub use error::EffectsError;
pub use notify::NotifyPort;
pub use pull_request::{PullRequestDiff, PullRequestPort};
pub use vcs::{LandSpec, MergeRefSpec, PullRequestHead, VcsPort};

use coalesce_engine::{EngineCommand, EngineEvent, PullRequestId};
use std::future::Future;
use std::pin::Pin;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

fn parse_tree_conflict_pr(
    err: &EffectsError,
    pull_requests: &[PullRequestId],
) -> Option<PullRequestId> {
    let msg = err.to_string();
    let marker = "COALESCE_TREE_CONFLICT:";
    let pos = msg.find(marker)?;
    let rest = &msg[pos + marker.len()..];
    let pr_num = rest.split(':').next()?.parse::<u64>().ok()?;
    let pr = PullRequestId(pr_num);
    if pull_requests.contains(&pr) {
        Some(pr)
    } else {
        pull_requests.last().copied()
    }
}

/// Routes [`EngineCommand`] values from the engine to the appropriate port.
pub struct CommandDispatcher<V, C, N> {
    pub vcs: V,
    pub ci: C,
    pub notify: N,
}

impl<V, C, N> CommandDispatcher<V, C, N>
where
    V: VcsPort,
    C: CiPort,
    N: NotifyPort,
{
    pub fn new(vcs: V, ci: C, notify: N) -> Self {
        Self { vcs, ci, notify }
    }

    pub fn dispatch<'a>(
        &'a self,
        cmd: EngineCommand,
    ) -> BoxFuture<'a, Result<Vec<EngineEvent>, EffectsError>> {
        Box::pin(async move {
            match cmd {
                EngineCommand::StartBatch {
                    batch,
                    pull_requests,
                    base_revision,
                } => {
                    let spec = MergeRefSpec {
                        batch,
                        pull_requests: pull_requests.clone(),
                        base_revision,
                    };
                    match self.vcs.create_speculative_merge(spec).await {
                        Ok(revision) => {
                            Ok(vec![EngineEvent::BatchRevisionReady { batch, revision }])
                        }
                        Err(e) => {
                            if let Some(drop_pr) = parse_tree_conflict_pr(&e, &pull_requests) {
                                Ok(vec![EngineEvent::BatchTreeConflict {
                                    batch,
                                    drop_pr,
                                    reason: e.to_string(),
                                }])
                            } else {
                                Err(e)
                            }
                        }
                    }
                }
                EngineCommand::RunCi { batch, revision } => {
                    let run = self.ci.trigger_batch(batch, revision).await?;
                    let status = self.ci.poll_until_complete(&run).await?;
                    Ok(match status {
                        CiStatus::Passed => vec![EngineEvent::BatchCiPassed { batch }],
                        CiStatus::Failed { reason } => {
                            vec![EngineEvent::BatchCiFailed {
                                batch,
                                reason,
                                kind: coalesce_engine::CiFailureKind::Unknown,
                                culprit_belief: None,
                                failure_evidence: None,
                            }]
                        }
                        CiStatus::Cancelled { reason } => {
                            vec![EngineEvent::BatchCiFailed {
                                batch,
                                reason,
                                kind: coalesce_engine::CiFailureKind::Unknown,
                                culprit_belief: None,
                                failure_evidence: None,
                            }]
                        }
                        CiStatus::Transient { reason } => {
                            vec![EngineEvent::BatchCiFailed {
                                batch,
                                reason,
                                kind: coalesce_engine::CiFailureKind::Transient,
                                culprit_belief: None,
                                failure_evidence: None,
                            }]
                        }
                    })
                }
                EngineCommand::LandTestedRevision {
                    batch,
                    revision,
                    pull_requests,
                } => {
                    let spec = LandSpec {
                        batch,
                        revision,
                        pull_requests: pull_requests.clone(),
                    };
                    let mut events = Vec::with_capacity(spec.pull_requests.len());
                    for pr in spec.pull_requests {
                        match self.vcs.merge_pull_request(pr, Some(&spec.revision)).await {
                            Ok(()) => events.push(EngineEvent::MergeSucceeded { pr }),
                            Err(e) => {
                                return Ok(vec![EngineEvent::MergeFailed {
                                    pr,
                                    reason: e.to_string(),
                                }]);
                            }
                        }
                    }
                    Ok(events)
                }
                EngineCommand::NotifyEvicted { pr, reason } => {
                    self.notify.queue_evicted(pr, &reason).await?;
                    Ok(vec![])
                }
                EngineCommand::NotifyUser { pr, reason } => {
                    self.notify.queue_message(pr, &reason).await?;
                    Ok(vec![])
                }
                EngineCommand::RunTipChecks { .. } => Ok(vec![]),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use coalesce_engine::PullRequestId;

    #[test]
    fn tree_conflict_parses_vcs_prefixed_error() {
        let err = EffectsError::Vcs(
            "vcs: COALESCE_TREE_CONFLICT:42:GitHub PUT merge 409 Conflict".into(),
        );
        let prs = vec![PullRequestId(40), PullRequestId(42)];
        assert_eq!(parse_tree_conflict_pr(&err, &prs), Some(PullRequestId(42)));
    }
}
