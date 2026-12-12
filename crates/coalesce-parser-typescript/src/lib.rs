//! TypeScript import graph via oxc.

mod imports;

use coalesce_parser::{
    path_is_file, DependencyGraph, LanguageParser, ParseError, TargetId, TargetKind, WorkspaceRoot,
};
pub use imports::{build_import_graph, imports_in_typescript_source};

pub struct TypeScriptParser;

impl LanguageParser for TypeScriptParser {
    fn language_id(&self) -> &'static str {
        "typescript"
    }

    fn build_graph(&self, root: &WorkspaceRoot) -> Result<DependencyGraph, ParseError> {
        let present =
            path_is_file(root, "package.json") || path_is_file(root, "pnpm-workspace.yaml");
        if !present {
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
