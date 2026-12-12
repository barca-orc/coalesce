use coalesce_parser::{ImportGraph, ParseError, WorkspaceRoot};
use oxc_allocator::Allocator;
use oxc_ast::ast::Statement;
use oxc_parser::Parser;
use oxc_span::SourceType;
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
        let ext = path.extension().and_then(|s| s.to_str());
        if !matches!(ext, Some("ts") | Some("tsx") | Some("mts")) {
            continue;
        }
        let rel = path
            .strip_prefix(&root.0)
            .map_err(|e| ParseError::IoMessage(e.to_string()))?
            .to_path_buf();
        let source =
            std::fs::read_to_string(path).map_err(|e| ParseError::IoMessage(e.to_string()))?;
        let imported = imports_in_typescript_source(&rel, &source)?;
        if !imported.is_empty() {
            graph.edges.insert(rel, imported);
        }
    }
    Ok(graph)
}

pub fn imports_in_typescript_source(
    relative_file: &Path,
    source: &str,
) -> Result<BTreeSet<PathBuf>, ParseError> {
    let allocator = Allocator::default();
    let source_type = SourceType::from_path(relative_file).unwrap_or(SourceType::ts());
    let parsed = Parser::new(&allocator, source, source_type).parse();
    if !parsed.errors.is_empty() {
        return Err(ParseError::SyntaxMessage(format!("{:?}", parsed.errors[0])));
    }
    let mut out = BTreeSet::new();
    for stmt in &parsed.program.body {
        if let Statement::ImportDeclaration(decl) = stmt {
            let spec = decl.source.value.as_str();
            if let Some(resolved) = resolve_ts_specifier(relative_file, spec) {
                out.insert(resolved);
            }
        }
    }
    Ok(out)
}

fn resolve_ts_specifier(from_file: &Path, spec: &str) -> Option<PathBuf> {
    if spec.starts_with('.') {
        let base = from_file.parent()?.join(spec);
        return Some(with_ts_extension(base));
    }
    None
}

fn with_ts_extension(path: PathBuf) -> PathBuf {
    if path.extension().is_some() {
        path
    } else {
        path.with_extension("ts")
    }
}
