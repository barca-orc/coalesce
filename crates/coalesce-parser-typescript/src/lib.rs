//! TypeScript / JavaScript monorepo parser stub (pnpm, npm workspaces, vitest).

use coalesce_parser::{
    path_is_file, DependencyGraph, LanguageParser, ParseError, TargetId, TargetKind, WorkspaceRoot,
};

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

        let mut graph = DependencyGraph::default();
        let target = TargetId("vitest::workspace".into());
        graph.targets.insert(target.clone(), TargetKind::Unit);
        if path_is_file(root, "package.json") {
            graph
                .file_to_targets
                .entry(root.0.join("package.json"))
                .or_default()
                .insert(target);
        }

        Ok(graph)
    }
}
