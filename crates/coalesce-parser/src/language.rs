use crate::graph::DependencyGraph;
use crate::ParseError;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceRoot(pub PathBuf);

#[derive(Clone, Debug, Default)]
pub struct ChangedFiles {
    pub paths: Vec<PathBuf>,
}

impl ChangedFiles {
    pub fn from_paths(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            paths: paths.into_iter().collect(),
        }
    }
}

/// Parses one language ecosystem within a monorepo workspace.
pub trait LanguageParser: Send + Sync {
    fn language_id(&self) -> &'static str;

    fn build_graph(&self, root: &WorkspaceRoot) -> Result<DependencyGraph, ParseError>;

    /// Optional fast path: only revisit files in `changed` when incrementally updating.
    fn update_graph(
        &self,
        root: &WorkspaceRoot,
        base: &DependencyGraph,
        changed: &ChangedFiles,
    ) -> Result<DependencyGraph, ParseError> {
        let _ = (root, base, changed);
        self.build_graph(root)
    }
}

/// Aggregates parsers (Python + TS + Rust, …) for a single workspace.
#[derive(Default)]
pub struct ParserRegistry {
    parsers: Vec<Box<dyn LanguageParser>>,
}

impl ParserRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, parser: Box<dyn LanguageParser>) {
        self.parsers.push(parser);
    }

    pub fn build_graph(&self, root: &WorkspaceRoot) -> Result<DependencyGraph, ParseError> {
        let mut graph = DependencyGraph::default();
        for parser in &self.parsers {
            graph = graph.merge(parser.build_graph(root)?);
        }
        Ok(graph)
    }

    pub fn detect_languages(&self, root: &WorkspaceRoot) -> Vec<&'static str> {
        self.parsers
            .iter()
            .filter(|p| language_present(p.language_id(), root))
            .map(|p| p.language_id())
            .collect()
    }
}

fn language_present(language: &str, root: &WorkspaceRoot) -> bool {
    let root = root.0.as_path();
    match language {
        "rust" => root.join("Cargo.toml").is_file(),
        "python" => root.join("pyproject.toml").is_file() || root.join("setup.py").is_file(),
        "typescript" => {
            root.join("package.json").is_file() || root.join("pnpm-workspace.yaml").is_file()
        }
        _ => false,
    }
}

/// Helper for adapters that need path checks.
pub fn path_is_file(root: &WorkspaceRoot, relative: impl AsRef<Path>) -> bool {
    root.0.join(relative).is_file()
}
