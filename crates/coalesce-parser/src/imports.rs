//! File-level import closure over a workspace (language-specific resolvers).

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct ImportGraph {
    /// source file (relative) → imported files (relative)
    pub edges: std::collections::BTreeMap<PathBuf, BTreeSet<PathBuf>>,
}

impl ImportGraph {
    pub fn closure_from(&self, entry: &Path) -> BTreeSet<PathBuf> {
        let entry = normalize_path(entry);
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::new();
        seen.insert(entry.clone());
        queue.push_back(entry);
        while let Some(current) = queue.pop_front() {
            if let Some(nexts) = self.edges.get(&current) {
                for n in nexts {
                    if seen.insert(n.clone()) {
                        queue.push_back(n.clone());
                    }
                }
            }
        }
        seen
    }
}

pub fn normalize_path(path: &Path) -> PathBuf {
    path.iter().collect()
}

/// Map absolute import names to project-relative `.py` paths (fixture layout).
pub fn python_module_to_file(module: &str) -> PathBuf {
    let path = module.replace('.', "/");
    PathBuf::from(format!("{path}.py"))
}

pub fn resolve_python_relative(base_file: &Path, module: &str, level: u32) -> Option<PathBuf> {
    if level == 0 {
        return Some(python_module_to_file(module));
    }
    let mut dir = base_file.parent()?;
    for _ in 1..level {
        dir = dir.parent()?;
    }
    if module.is_empty() {
        return None;
    }
    let joined = dir.join(module.replace('.', "/"));
    Some(joined.with_extension("py"))
}
