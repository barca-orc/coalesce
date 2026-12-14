//! File-level import closure over a workspace (language-specific resolvers).

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct ImportGraph {
    /// source file (relative) → imported files (relative)
    pub edges: std::collections::BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    /// Files present in the tree whose imports could not be parsed (partial graph).
    pub unparseable: BTreeSet<PathBuf>,
}

impl ImportGraph {
    /// Union of two graphs (e.g. one per language over the same tree).
    pub fn merge(&mut self, other: ImportGraph) {
        for (from, to) in other.edges {
            self.edges.entry(from).or_default().extend(to);
        }
        self.unparseable.extend(other.unparseable);
    }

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
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            std::path::Component::Normal(seg) => out.push(seg),
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                out.push(component.as_os_str());
            }
        }
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn normalize_strips_dot_segments() {
        assert_eq!(
            normalize_path(Path::new("tests/../src/index.ts")),
            PathBuf::from("src/index.ts")
        );
        assert_eq!(
            normalize_path(Path::new("src/./total.ts")),
            PathBuf::from("src/total.ts")
        );
    }
}
