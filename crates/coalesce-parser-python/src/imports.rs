use coalesce_parser::{
    python_module_to_file, resolve_python_relative, ImportGraph, ParseError, WorkspaceRoot,
};
use ruff_python_ast::{Stmt, Suite};
use ruff_python_parser::parse_module;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub fn build_import_graph(root: &WorkspaceRoot) -> Result<ImportGraph, ParseError> {
    let mut graph = ImportGraph::default();
    for entry in WalkDir::new(&root.0).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("py") {
            continue;
        }
        let rel = path
            .strip_prefix(&root.0)
            .map_err(|e| ParseError::IoMessage(e.to_string()))?
            .to_path_buf();
        let source =
            std::fs::read_to_string(path).map_err(|e| ParseError::IoMessage(e.to_string()))?;
        let imported = imports_in_python_source(&rel, &source)?;
        if !imported.is_empty() {
            graph.edges.insert(rel, imported);
        }
    }
    Ok(graph)
}

pub fn imports_in_python_source(
    relative_file: &Path,
    source: &str,
) -> Result<BTreeSet<PathBuf>, ParseError> {
    let parsed = parse_module(source).map_err(|e| ParseError::SyntaxMessage(e.to_string()))?;
    let mut out = BTreeSet::new();
    walk_suite(parsed.suite(), relative_file, &mut out);
    Ok(out)
}

fn walk_suite(suite: &Suite, relative_file: &Path, out: &mut BTreeSet<PathBuf>) {
    for stmt in suite {
        match stmt {
            Stmt::Import(node) => {
                for alias in &node.names {
                    let name = alias.name.as_str();
                    let top = name.split('.').next().unwrap_or(name);
                    if !is_stdlib(top) {
                        out.insert(python_module_to_file(name));
                    }
                }
            }
            Stmt::ImportFrom(node) => {
                let module = node.module.as_deref().unwrap_or("");
                let resolved =
                    resolve_python_relative(relative_file, module, node.level).or_else(|| {
                        if node.level == 0 && !module.is_empty() {
                            Some(python_module_to_file(module))
                        } else {
                            None
                        }
                    });
                if let Some(path) = resolved {
                    out.insert(path);
                }
            }
            Stmt::FunctionDef(f) => walk_suite(&f.body, relative_file, out),
            Stmt::ClassDef(c) => walk_suite(&c.body, relative_file, out),
            Stmt::If(i) => {
                walk_suite(&i.body, relative_file, out);
                for clause in &i.elif_else_clauses {
                    walk_suite(&clause.body, relative_file, out);
                }
            }
            _ => {}
        }
    }
}

fn is_stdlib(top: &str) -> bool {
    matches!(
        top,
        "abc"
            | "asyncio"
            | "collections"
            | "contextlib"
            | "dataclasses"
            | "enum"
            | "functools"
            | "io"
            | "itertools"
            | "json"
            | "logging"
            | "os"
            | "pathlib"
            | "re"
            | "sys"
            | "time"
            | "typing"
            | "unittest"
    )
}
