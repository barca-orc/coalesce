use crate::error::EngineError;
use crate::event::EngineEvent;
use crate::ids::{BatchId, PullRequestId};
use crate::queue::{Batch, BatchStatus, QueueItem, QueueItemStatus};
use serde::{Deserialize, Serialize};

/// Commands for the effect layer to execute after an engine step.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EngineCommand {
    StartBatch {
        batch: BatchId,
        pull_requests: Vec<PullRequestId>,
    },
    RunCi {
        batch: BatchId,
        revision: crate::ids::Revision,
    },
    MergePullRequest {
        pr: PullRequestId,
    },
    NotifyEvicted {
        pr: PullRequestId,
        reason: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EngineConfig {
    /// Maximum PRs merged together in one speculative revision.
    pub max_batch_size: usize,
    /// Maximum batches testing concurrently (placeholder for parallel CI).
    pub max_parallel_batches: usize,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            max_batch_size: 5,
            max_parallel_batches: 1,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EngineSnapshot {
    pub config: EngineConfig,
    pub queue: Vec<QueueItem>,
    pub batches: Vec<Batch>,
    next_batch_id: u32,
}

#[derive(Clone, Debug)]
pub struct StepResult {
    pub snapshot: EngineSnapshot,
    pub commands: Vec<EngineCommand>,
}

/// Pure merge-queue state machine.
#[derive(Clone, Debug)]
pub struct Engine {
    inner: EngineSnapshot,
}

impl Engine {
    pub fn new(config: EngineConfig) -> Self {
        Self {
            inner: EngineSnapshot {
                config,
                ..Default::default()
            },
        }
    }

    pub fn from_snapshot(snapshot: EngineSnapshot) -> Self {
        Self { inner: snapshot }
    }

    pub fn snapshot(&self) -> &EngineSnapshot {
        &self.inner
    }

    pub fn step(&mut self, event: EngineEvent) -> Result<StepResult, EngineError> {
        let mut commands = Vec::new();

        match event {
            EngineEvent::Enqueue { pr } => self.enqueue(pr)?,
            EngineEvent::Dequeue { pr, reason } => {
                self.evict(pr, reason.clone())?;
                commands.push(EngineCommand::NotifyEvicted { pr, reason });
            }
            EngineEvent::BatchRevisionReady { batch, revision } => {
                self.set_batch_testing(batch, revision.clone())?;
                commands.push(EngineCommand::RunCi { batch, revision });
            }
            EngineEvent::BatchCiPassed { batch } => self.batch_passed(batch)?,
            EngineEvent::BatchCiFailed { batch, reason } => {
                self.batch_failed(batch, reason)?;
            }
            EngineEvent::MergeSucceeded { pr } => self.mark_merged(pr)?,
            EngineEvent::MergeFailed { pr, reason } => {
                self.evict(pr, reason)?;
            }
            EngineEvent::TargetBranchAdvanced { .. } => {
                // TODO: invalidate in-flight batches when semantics are defined in tests.
            }
        }

        self.maybe_start_batch(&mut commands);

        Ok(StepResult {
            snapshot: self.inner.clone(),
            commands,
        })
    }

    fn enqueue(&mut self, pr: PullRequestId) -> Result<(), EngineError> {
        if self.inner.queue.iter().any(|q| q.pr == pr) {
            return Ok(());
        }
        self.inner.queue.push(QueueItem {
            pr,
            status: QueueItemStatus::Pending,
        });
        Ok(())
    }

    fn evict(&mut self, pr: PullRequestId, reason: String) -> Result<(), EngineError> {
        let item = self
            .inner
            .queue
            .iter_mut()
            .find(|q| q.pr == pr)
            .ok_or(EngineError::UnknownPullRequest(pr))?;
        item.status = QueueItemStatus::Evicted { reason };
        Ok(())
    }

    fn set_batch_testing(
        &mut self,
        batch: BatchId,
        revision: crate::ids::Revision,
    ) -> Result<(), EngineError> {
        let b = self
            .inner
            .batches
            .iter_mut()
            .find(|b| b.id == batch)
            .ok_or(EngineError::UnknownBatch(batch))?;
        b.status = BatchStatus::Testing { revision };
        Ok(())
    }

    fn batch_passed(&mut self, batch: BatchId) -> Result<(), EngineError> {
        let prs: Vec<_> = {
            let b = self
                .inner
                .batches
                .iter_mut()
                .find(|b| b.id == batch)
                .ok_or(EngineError::UnknownBatch(batch))?;
            b.status = BatchStatus::Passed;
            b.pull_requests.clone()
        };
        for pr in prs {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == pr) {
                item.status = QueueItemStatus::ReadyToMerge;
            }
        }
        Ok(())
    }

    fn batch_failed(&mut self, batch: BatchId, reason: String) -> Result<(), EngineError> {
        let prs: Vec<_> = {
            let b = self
                .inner
                .batches
                .iter_mut()
                .find(|b| b.id == batch)
                .ok_or(EngineError::UnknownBatch(batch))?;
            b.status = BatchStatus::Failed {
                reason: reason.clone(),
            };
            b.pull_requests.clone()
        };
        for pr in prs {
            let _ = self.evict(pr, reason.clone());
        }
        Ok(())
    }

    fn mark_merged(&mut self, pr: PullRequestId) -> Result<(), EngineError> {
        let item = self
            .inner
            .queue
            .iter_mut()
            .find(|q| q.pr == pr)
            .ok_or(EngineError::UnknownPullRequest(pr))?;
        item.status = QueueItemStatus::Merged;
        Ok(())
    }

    fn maybe_start_batch(&mut self, commands: &mut Vec<EngineCommand>) {
        let active = self
            .inner
            .batches
            .iter()
            .filter(|b| matches!(b.status, BatchStatus::Forming | BatchStatus::Testing { .. }))
            .count();
        if active >= self.inner.config.max_parallel_batches {
            return;
        }

        let pending: Vec<_> = self
            .inner
            .queue
            .iter()
            .filter(|q| q.status == QueueItemStatus::Pending)
            .map(|q| q.pr)
            .take(self.inner.config.max_batch_size)
            .collect();

        if pending.is_empty() {
            return;
        }

        let batch_id = BatchId(self.inner.next_batch_id);
        self.inner.next_batch_id += 1;

        for pr in &pending {
            if let Some(item) = self.inner.queue.iter_mut().find(|q| q.pr == *pr) {
                item.status = QueueItemStatus::InBatch { batch: batch_id };
            }
        }

        self.inner.batches.push(Batch {
            id: batch_id,
            pull_requests: pending.clone(),
            status: BatchStatus::Forming,
        });

        commands.push(EngineCommand::StartBatch {
            batch: batch_id,
            pull_requests: pending,
        });

        for pr in self
            .inner
            .queue
            .iter()
            .filter(|q| q.status == QueueItemStatus::ReadyToMerge)
            .map(|q| q.pr)
            .collect::<Vec<_>>()
        {
            commands.push(EngineCommand::MergePullRequest { pr });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::Revision;

    #[test]
    fn enqueue_starts_batch_and_emits_start_command() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 2,
            max_parallel_batches: 1,
        });

        let result = engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(1),
            })
            .expect("enqueue");

        assert_eq!(result.commands.len(), 1);
        assert!(matches!(
            result.commands[0],
            EngineCommand::StartBatch { .. }
        ));
        assert!(matches!(
            result.snapshot.queue[0].status,
            QueueItemStatus::InBatch { .. }
        ));
    }

    #[test]
    fn batch_pass_then_ci_ready_merges() {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(42),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("abc".into()),
            })
            .unwrap();
        let result = engine
            .step(EngineEvent::BatchCiPassed { batch: BatchId(0) })
            .unwrap();

        assert_eq!(
            result.snapshot.queue[0].status,
            QueueItemStatus::ReadyToMerge
        );
    }
}
