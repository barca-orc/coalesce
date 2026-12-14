use coalesce_parser::{normalize_path, ImportGraph, ParseError, WorkspaceRoot};
use oxc_allocator::Allocator;
use oxc_ast::ast::Statement;
use oxc_parser::Parser;
use oxc_span::SourceType;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Workspace package name → its folder (relative) and entry file.
type WorkspacePackages = BTreeMap<String, (PathBuf, PathBuf)>;

fn skip_dir(entry: &walkdir::DirEntry) -> bool {
    let name = entry.file_name().to_string_lossy();
    entry.depth() > 0 && (name == "node_modules" || name.starts_with('.'))
}

/// Packages declared by `package.json` files in the tree (`name` + `exports`/`module`/`main`).
fn workspace_packages(root: &Path) -> WorkspacePackages {
    let mut out = WorkspacePackages::new();
    let walker = WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| !skip_dir(e));
    for entry in walker.filter_map(|e| e.ok()) {
        if entry.file_name() != "package.json" {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let Some(name) = json.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(dir) = entry
            .path()
            .parent()
            .and_then(|d| d.strip_prefix(root).ok())
            .map(normalize_path)
        else {
            continue;
        };
        let main = ["exports", "module", "main"]
            .iter()
            .find_map(|k| json.get(*k).and_then(|v| v.as_str()))
            .unwrap_or("index.ts");
        out.insert(
            name.to_string(),
            (dir.clone(), normalize_path(&dir.join(main))),
        );
    }
    out
}

pub fn build_import_graph(root: &WorkspaceRoot) -> Result<ImportGraph, ParseError> {
    let mut graph = ImportGraph::default();
    let packages = workspace_packages(&root.0);
    for entry in WalkDir::new(&root.0)
        .into_iter()
        .filter_entry(|e| !skip_dir(e))
        .filter_map(|e| e.ok())
    {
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
        let Ok(source) = std::fs::read_to_string(path) else {
            graph.unparseable.insert(rel);
            continue;
        };
        let imported = match imports_with_packages(&rel, &source, &packages) {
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
    imports_with_packages(relative_file, source, &WorkspacePackages::new())
}

fn imports_with_packages(
    relative_file: &Path,
    source: &str,
    packages: &WorkspacePackages,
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
                add_ts_specifier(
                    &mut out,
                    relative_file,
                    packages,
                    decl.source.value.as_str(),
                );
            }
            Statement::ExportNamedDeclaration(decl) => {
                if let Some(source) = &decl.source {
                    add_ts_specifier(&mut out, relative_file, packages, source.value.as_str());
                }
            }
            Statement::ExportAllDeclaration(decl) => {
                add_ts_specifier(
                    &mut out,
                    relative_file,
                    packages,
                    decl.source.value.as_str(),
                );
            }
            _ => {}
        }
    }
    Ok(out)
}

fn add_ts_specifier(
    out: &mut BTreeSet<PathBuf>,
    relative_file: &Path,
    packages: &WorkspacePackages,
    spec: &str,
) {
    if let Some(resolved) = resolve_ts_specifier(relative_file, packages, spec) {
        out.insert(resolved);
    }
}

fn resolve_ts_specifier(
    from_file: &Path,
    packages: &WorkspacePackages,
    spec: &str,
) -> Option<PathBuf> {
    if spec.starts_with('.') {
        let base = from_file.parent()?.join(spec);
        let resolved = with_ts_extension(base);
        return Some(normalize_path(&resolved));
    }
    // `@scope/name` or `name`, optionally followed by a subpath.
    let parts: Vec<&str> = spec.split('/').collect();
    let name_len = if spec.starts_with('@') { 2 } else { 1 };
    if parts.len() < name_len {
        return None;
    }
    let (dir, main) = packages.get(&parts[..name_len].join("/"))?;
    if parts.len() == name_len {
        return Some(main.clone());
    }
    let sub = parts[name_len..].join("/");
    Some(normalize_path(&with_ts_extension(dir.join(sub))))
}

fn with_ts_extension(path: PathBuf) -> PathBuf {
    if path.extension().is_some() {
        path
    } else {
        path.with_extension("ts")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_package_specifier_resolves_to_its_entry() {
        let mut packages = WorkspacePackages::new();
        packages.insert(
            "@shop/rates".into(),
            (
                "packages/rates".into(),
                "packages/rates/src/index.ts".into(),
            ),
        );
        let from = Path::new("packages/app/src/total.ts");
        assert_eq!(
            resolve_ts_specifier(from, &packages, "@shop/rates"),
            Some(PathBuf::from("packages/rates/src/index.ts"))
        );
        assert_eq!(
            resolve_ts_specifier(from, &packages, "@shop/rates/src/extra"),
            Some(PathBuf::from("packages/rates/src/extra.ts"))
        );
        assert_eq!(resolve_ts_specifier(from, &packages, "node:test"), None);
    }
}
