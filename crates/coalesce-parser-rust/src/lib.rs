//! Rust (`cargo`) workspace parser — crate and test targets as graph nodes.
//!
//! Real import/`mod` analysis will land with the first parser test fixtures.

use coalesce_parser::{
    path_is_file, DependencyGraph, LanguageParser, ParseError, TargetId, TargetKind, WorkspaceRoot,
};

pub struct RustParser;

impl LanguageParser for RustParser {
    fn language_id(&self) -> &'static str {
        "rust"
    }

    fn build_graph(&self, root: &WorkspaceRoot) -> Result<DependencyGraph, ParseError> {
        if !path_is_file(root, "Cargo.toml") {
            return Ok(DependencyGraph::default());
        }

        let mut graph = DependencyGraph::default();
        let workspace_target = TargetId("cargo::workspace".into());
        graph
            .targets
            .insert(workspace_target.clone(), TargetKind::Unit);
        graph
            .file_to_targets
            .entry(root.0.join("Cargo.toml"))
            .or_default()
            .insert(workspace_target);

        Ok(graph)
    }
}
