use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// A runnable test target (package, crate, pytest node, vitest project, …).
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct TargetId(pub String);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TargetKind {
    Unit,
    Integration,
    EndToEnd,
    Unknown,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DependencyGraph {
    /// Targets keyed by id.
    pub targets: BTreeMap<TargetId, TargetKind>,
    /// Directed edges: dependency → dependent (if A must pass before B).
    pub edges: BTreeSet<(TargetId, TargetId)>,
    /// Map source files to the targets that import them (for change propagation).
    pub file_to_targets: BTreeMap<PathBuf, BTreeSet<TargetId>>,
}

impl DependencyGraph {
    pub fn merge(mut self, other: DependencyGraph) -> Self {
        for (k, v) in other.targets {
            self.targets.entry(k).or_insert(v);
        }
        self.edges.extend(other.edges);
        for (path, targets) in other.file_to_targets {
            self.file_to_targets
                .entry(path)
                .or_default()
                .extend(targets);
        }
        self
    }

    /// Returns targets that should run when `changed_files` land (transitive closure TBD in tests).
    pub fn affected_by_files<'a>(
        &'a self,
        changed_files: impl IntoIterator<Item = &'a PathBuf>,
    ) -> BTreeSet<&'a TargetId> {
        let mut out = BTreeSet::new();
        for path in changed_files {
            if let Some(targets) = self.file_to_targets.get(path) {
                for t in targets {
                    out.insert(t);
                }
            }
        }
        out
    }
}
