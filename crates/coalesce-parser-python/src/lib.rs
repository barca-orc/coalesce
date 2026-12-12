//! Python package / pytest collector parser stub.

use coalesce_parser::{
    path_is_file, DependencyGraph, LanguageParser, ParseError, TargetId, TargetKind, WorkspaceRoot,
};

pub struct PythonParser;

impl LanguageParser for PythonParser {
    fn language_id(&self) -> &'static str {
        "python"
    }

    fn build_graph(&self, root: &WorkspaceRoot) -> Result<DependencyGraph, ParseError> {
        let has_python = path_is_file(root, "pyproject.toml") || path_is_file(root, "setup.py");
        if !has_python {
            return Ok(DependencyGraph::default());
        }

        let mut graph = DependencyGraph::default();
        let target = TargetId("pytest::workspace".into());
        graph.targets.insert(target.clone(), TargetKind::Unit);
        if path_is_file(root, "pyproject.toml") {
            graph
                .file_to_targets
                .entry(root.0.join("pyproject.toml"))
                .or_default()
                .insert(target);
        }

        Ok(graph)
    }
}
