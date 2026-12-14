//! Python import graph and pytest targets via Ruff's parser.

mod imports;

use coalesce_parser::{
    path_is_file, DependencyGraph, LanguageParser, ParseError, TargetId, TargetKind, WorkspaceRoot,
};
pub use imports::{
    build_import_graph, discover_python_source_roots, import_targets_including_missing,
    imports_in_python_source,
};

/// Check whether a pytest selector names a function or a method defined in this source file.
pub fn defines_pytest_node(source: &str, node: &str) -> bool {
    use ruff_python_ast::Stmt;
    let Ok(module) = ruff_python_parser::parse_module(source) else {
        return false;
    };
    let mut suite = module.suite();
    let mut parts = node.split("::").peekable();
    while let Some(name) = parts.next() {
        if parts.peek().is_none() {
            return suite
                .iter()
                .any(|stmt| matches!(stmt, Stmt::FunctionDef(def) if def.name.as_str() == name));
        }
        let Some(class) = suite.iter().find_map(|stmt| match stmt {
            Stmt::ClassDef(class) if class.name.as_str() == name => Some(class),
            _ => None,
        }) else {
            return false;
        };
        suite = &class.body;
    }
    false
}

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
