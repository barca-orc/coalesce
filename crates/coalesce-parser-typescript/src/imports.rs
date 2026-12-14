use coalesce_parser::{normalize_path, ImportGraph, ParseError, WorkspaceRoot};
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
        let rel = normalize_path(
            path.strip_prefix(&root.0)
                .map_err(|e| ParseError::IoMessage(e.to_string()))?,
        );
        let source =
            std::fs::read_to_string(path).map_err(|e| ParseError::IoMessage(e.to_string()))?;
        let imported = match imports_in_typescript_source(&rel, &source) {
            Ok(imported) => imported,
            Err(ParseError::SyntaxMessage(_)) => {
                graph.unparseable.insert(rel);
                continue;
            }
            Err(e) => return Err(e),
        };
        if !imported.is_empty() {
            let imported = imported.into_iter().map(|p| normalize_path(&p)).collect();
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
        match stmt {
            Statement::ImportDeclaration(decl) => {
                add_ts_specifier(&mut out, relative_file, decl.source.value.as_str());
            }
            Statement::ExportNamedDeclaration(decl) => {
                if let Some(source) = &decl.source {
                    add_ts_specifier(&mut out, relative_file, source.value.as_str());
                }
            }
            Statement::ExportAllDeclaration(decl) => {
                add_ts_specifier(&mut out, relative_file, decl.source.value.as_str());
            }
            _ => {}
        }
    }
    Ok(out)
}

fn add_ts_specifier(out: &mut BTreeSet<PathBuf>, relative_file: &Path, spec: &str) {
    if let Some(resolved) = resolve_ts_specifier(relative_file, spec) {
        out.insert(resolved);
    }
}

fn resolve_ts_specifier(from_file: &Path, spec: &str) -> Option<PathBuf> {
    if spec.starts_with('.') {
        let base = from_file.parent()?.join(spec);
        let resolved = with_ts_extension(base);
        return Some(normalize_path(&resolved));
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
