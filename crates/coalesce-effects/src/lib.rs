//! **Effects** are host integrations behind small async ports.
//!
//! Implementations (GitHub, GitLab, Depot, Buildkite, …) live in separate crates
//! so the engine and tests stay free of network I/O.

mod ci;
mod error;
mod notify;
mod vcs;

pub use ci::{CiPort, CiRunId, CiStatus};
pub use error::EffectsError;
pub use notify::NotifyPort;
pub use vcs::{MergeRefSpec, PullRequestHead, VcsPort};

use coalesce_engine::{EngineCommand, EngineEvent};
use std::future::Future;
use std::pin::Pin;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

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
                } => {
                    let spec = MergeRefSpec {
                        batch,
                        pull_requests,
                    };
                    let revision = self.vcs.create_speculative_merge(spec).await?;
                    Ok(vec![EngineEvent::BatchRevisionReady { batch, revision }])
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
                            }]
                        }
                        CiStatus::Cancelled { reason } => {
                            vec![EngineEvent::BatchCiFailed {
                                batch,
                                reason,
                                kind: coalesce_engine::CiFailureKind::Unknown,
                            }]
                        }
                        CiStatus::Transient { reason } => {
                            vec![EngineEvent::BatchCiFailed {
                                batch,
                                reason,
                                kind: coalesce_engine::CiFailureKind::Transient,
                            }]
                        }
                    })
                }
                EngineCommand::MergePullRequest { pr } => {
                    match self.vcs.merge_pull_request(pr).await {
                        Ok(()) => Ok(vec![EngineEvent::MergeSucceeded { pr }]),
                        Err(e) => Ok(vec![EngineEvent::MergeFailed {
                            pr,
                            reason: e.to_string(),
                        }]),
                    }
                }
                EngineCommand::NotifyEvicted { pr, reason } => {
                    self.notify.queue_evicted(pr, &reason).await?;
                    Ok(vec![])
                }
            }
        })
    }
}
