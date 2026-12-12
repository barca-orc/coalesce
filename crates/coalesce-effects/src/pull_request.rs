//! Host metadata for PRs (changed files, head SHA). Distinct from parsers and attribution math.

use crate::{BoxFuture, EffectsError};
use async_trait::async_trait;
use coalesce_engine::PullRequestId;
use coalesce_parser::ChangedFiles;
#[derive(Clone, Debug)]
pub struct PullRequestDiff {
    pub pr: PullRequestId,
    pub changed_files: ChangedFiles,
}

/// Maps pull requests to paths touched on the PR branch (GitHub compare, GitLab diff, …).
#[async_trait]
pub trait PullRequestPort: Send + Sync {
    fn changed_files(&self, pr: PullRequestId)
        -> BoxFuture<'_, Result<ChangedFiles, EffectsError>>;
}
