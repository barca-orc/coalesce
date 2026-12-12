use crate::ids::{BatchId, PullRequestId};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum EngineError {
    #[error("pull request {0} is not in the queue")]
    UnknownPullRequest(PullRequestId),
    #[error("batch {0} is unknown or already finished")]
    UnknownBatch(BatchId),
    #[error("batch {0} is not forming")]
    BatchNotForming(BatchId),
    #[error("invalid transition: {0}")]
    InvalidTransition(String),
    #[error("re-enqueue blocked for pull request {0} without a new arm generation")]
    ReenqueueBlocked(PullRequestId),
}
