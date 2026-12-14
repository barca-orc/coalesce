//! Host metadata for PRs (changed files, head SHA). Distinct from parsers and attribution math.

use crate::{BoxFuture, EffectsError};
use async_trait::async_trait;
use coalesce_engine::PullRequestId;
use coalesce_parser::ChangedFiles;
use std::{collections::BTreeMap, path::PathBuf};
#[derive(Clone, Debug)]
pub struct PullRequestDiff {
    pub pr: PullRequestId,
    pub changed_files: ChangedFiles,
    /// Unified diff hunks for text files when provided by the host.
    pub patches: BTreeMap<PathBuf, String>,
}

/// Maps pull requests to paths touched on the PR branch (GitHub compare, GitLab diff, …).
#[async_trait]
pub trait PullRequestPort: Send + Sync {
    fn changed_files(&self, pr: PullRequestId)
        -> BoxFuture<'_, Result<ChangedFiles, EffectsError>>;

    fn diff(&self, pr: PullRequestId) -> BoxFuture<'_, Result<PullRequestDiff, EffectsError>> {
        Box::pin(async move {
            Ok(PullRequestDiff {
                pr,
                changed_files: self.changed_files(pr).await?,
                patches: BTreeMap::new(),
            })
        })
    }
}
