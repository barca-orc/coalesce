//! Python import graph and pytest targets via Ruff's parser.

mod imports;

use coalesce_parser::{
    path_is_file, DependencyGraph, LanguageParser, ParseError, TargetId, TargetKind, WorkspaceRoot,
};
pub use imports::{
    build_import_graph, discover_python_source_roots, import_targets_including_missing,
    imports_in_python_source,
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

        let import_graph = build_import_graph(root)?;
        let mut graph = DependencyGraph::default();
        for (file, targets) in import_graph.edges {
            let target = TargetId(format!("file::{}", file.display()));
            graph.targets.insert(target.clone(), TargetKind::Unit);
            graph
                .file_to_targets
                .entry(root.0.join(&file))
                .or_default()
                .insert(target.clone());
            for dep in targets {
                graph
                    .edges
                    .insert((TargetId(format!("file::{}", dep.display())), target.clone()));
            }
        }
        Ok(graph)
    }
}
