use coalesce_parser::{
    path_is_file, resolve_python_relative, ImportGraph, ParseError, WorkspaceRoot,
};
use ruff_python_ast::{Stmt, Suite};
use ruff_python_parser::parse_module;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Directories under the workspace that may host importable Python packages.
pub fn discover_python_source_roots(workspace: &Path) -> Vec<PathBuf> {
    let mut roots = BTreeSet::new();
    roots.insert(PathBuf::new());

    for entry in WalkDir::new(workspace)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
    {
        let name = entry.file_name().to_string_lossy();
        if name == "pyproject.toml"
            || name == "pytest.ini"
            || name == "setup.cfg"
            || name == "conftest.py"
        {
            if let Some(parent) = entry.path().parent() {
                if let Ok(rel) = parent.strip_prefix(workspace) {
                    roots.insert(rel.to_path_buf());
                }
            }
        }
    }

    let mut ordered: Vec<PathBuf> = roots.into_iter().collect();
    ordered.sort_by_key(|p| p.components().count());
    ordered
}

fn module_path_candidates(module: &str) -> [PathBuf; 2] {
    let dotted = module.replace('.', "/");
    [
        PathBuf::from(format!("{dotted}.py")),
        PathBuf::from(format!("{dotted}/__init__.py")),
    ]
}

/// Resolve an absolute module name to a workspace-relative file if it exists under any root.
#[allow(dead_code)]
pub fn resolve_python_absolute_module(
    workspace: &Path,
    roots: &[PathBuf],
    module: &str,
) -> Option<PathBuf> {
    resolve_python_absolute_module_from(workspace, roots, None, module)
}

/// Prefer source roots that contain `from_file` so duplicate top-level packages resolve correctly.
pub fn resolve_python_absolute_module_from(
    workspace: &Path,
    roots: &[PathBuf],
    from_file: Option<&Path>,
    module: &str,
) -> Option<PathBuf> {
    let ws = WorkspaceRoot(workspace.to_path_buf());
    for root in roots_ordered_for_file(roots, from_file) {
        for candidate in module_path_candidates(module) {
            let rel = if root.as_os_str().is_empty() {
                candidate.clone()
            } else {
                root.join(&candidate)
            };
            if path_is_file(&ws, &rel) {
                return Some(rel);
            }
        }
    }
    None
}

fn roots_ordered_for_file<'a>(roots: &'a [PathBuf], from_file: Option<&Path>) -> Vec<&'a PathBuf> {
    let Some(from_file) = from_file else {
        return roots.iter().collect();
    };
    let from_dir = from_file.parent().unwrap_or(Path::new(""));
    let mut preferred: Vec<&PathBuf> = roots
        .iter()
        .filter(|r| !r.as_os_str().is_empty() && from_dir.starts_with(r.as_path()))
        .collect();
    preferred.sort_by_key(|r| std::cmp::Reverse(r.components().count()));
    let mut ordered = preferred;
    for root in roots {
        if !ordered.iter().any(|r| r.as_os_str() == root.as_os_str()) {
            ordered.push(root);
        }
    }
    ordered
}

/// Like [`resolve_python_absolute_module`] but returns the conventional path even when the file is absent.
pub fn hypothetical_python_module_path(
    roots: &[PathBuf],
    from_file: Option<&Path>,
    module: &str,
) -> Option<PathBuf> {
    let ordered = roots_ordered_for_file(roots, from_file);
    let root = ordered.first()?;
    let candidate = module_path_candidates(module).first()?.clone();
    Some(if root.as_os_str().is_empty() {
        candidate
    } else {
        root.join(&candidate)
    })
}

pub fn import_targets_including_missing(
    workspace: &Path,
    roots: &[PathBuf],
    relative_file: &Path,
    source: &str,
) -> Result<BTreeSet<PathBuf>, ParseError> {
    let parsed = parse_module(source).map_err(|e| ParseError::SyntaxMessage(e.to_string()))?;
    let mut out = BTreeSet::new();
    walk_suite_hypothetical(parsed.suite(), workspace, roots, relative_file, &mut out);
    Ok(out)
}

fn walk_suite_hypothetical(
    suite: &Suite,
    workspace: &Path,
    roots: &[PathBuf],
    relative_file: &Path,
    out: &mut BTreeSet<PathBuf>,
) {
    for stmt in suite {
        match stmt {
            Stmt::Import(node) => {
                for alias in &node.names {
                    let name = alias.name.as_str();
                    let top = name.split('.').next().unwrap_or(name);
                    if !is_stdlib(top) {
                        if let Some(path) = resolve_python_absolute_module_from(
                            workspace,
                            roots,
                            Some(relative_file),
                            name,
                        )
                        .or_else(|| {
                            hypothetical_python_module_path(roots, Some(relative_file), name)
                        }) {
                            out.insert(path);
                        }
                    }
                }
            }
            Stmt::ImportFrom(node) => {
                let module = node.module.as_deref().unwrap_or("");
                if node.level > 0 || !module.is_empty() {
                    if let Some(path) =
                        resolve_relative_import(workspace, roots, relative_file, module, node.level)
                            .or_else(|| {
                                if node.level == 0 && !module.is_empty() {
                                    hypothetical_python_module_path(
                                        roots,
                                        Some(relative_file),
                                        module,
                                    )
                                } else {
                                    None
                                }
                            })
                    {
                        out.insert(path);
                    }
                }
                if !node.names.is_empty() {
                    let prefix = if node.level > 0 {
                        relative_parent_module(relative_file, node.level, module)
                    } else {
                        module.to_string()
                    };
                    for alias in &node.names {
                        if alias.name.as_str() == "*" {
                            continue;
                        }
                        let full = if prefix.is_empty() {
                            alias.name.to_string()
                        } else {
                            format!("{}.{}", prefix, alias.name)
                        };
                        let top = full.split('.').next().unwrap_or(full.as_str());
                        if is_stdlib(top) {
                            continue;
                        }
                        if let Some(path) = resolve_python_absolute_module_from(
                            workspace,
                            roots,
                            Some(relative_file),
                            &full,
                        )
                        .or_else(|| {
                            hypothetical_python_module_path(roots, Some(relative_file), &full)
                        }) {
                            out.insert(path);
                        } else if node.level > 0 {
                            if let Some(path) = resolve_relative_import(
                                workspace,
                                roots,
                                relative_file,
                                &full,
                                node.level,
                            ) {
                                out.insert(path);
                            }
                        }
                    }
                }
            }
            Stmt::FunctionDef(f) => {
                walk_suite_hypothetical(&f.body, workspace, roots, relative_file, out)
            }
            Stmt::ClassDef(c) => {
                walk_suite_hypothetical(&c.body, workspace, roots, relative_file, out)
            }
            Stmt::If(i) => {
                walk_suite_hypothetical(&i.body, workspace, roots, relative_file, out);
                for clause in &i.elif_else_clauses {
                    walk_suite_hypothetical(&clause.body, workspace, roots, relative_file, out);
                }
            }
            _ => {}
        }
    }
}

fn resolve_relative_import(
    workspace: &Path,
    roots: &[PathBuf],
    base_file: &Path,
    module: &str,
    level: u32,
) -> Option<PathBuf> {
    let ws = WorkspaceRoot(workspace.to_path_buf());
    if let Some(rel) = resolve_python_relative(base_file, module, level) {
        if path_is_file(&ws, &rel) {
            return Some(rel);
        }
        if level > 0 {
            let pkg_init = rel.parent()?.join("__init__.py");
            if path_is_file(&ws, &pkg_init) {
                return Some(pkg_init);
            }
        }
    }
    if level == 0 && !module.is_empty() {
        return resolve_python_absolute_module_from(workspace, roots, Some(base_file), module);
    }
    None
}

fn is_test_python_file(relative: &Path) -> bool {
    relative
        .components()
        .any(|c| c.as_os_str() == "tests" || c.as_os_str() == "test")
        || relative
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("test_"))
}

fn inject_conftest_edges(graph: &mut ImportGraph, workspace: &Path) {
    let ws = WorkspaceRoot(workspace.to_path_buf());
    let mut test_files = BTreeSet::new();
    for entry in WalkDir::new(workspace).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("py") {
            continue;
        }
        if let Ok(rel) = path.strip_prefix(workspace) {
            if is_test_python_file(rel) {
                test_files.insert(rel.to_path_buf());
            }
        }
    }

    for test_file in test_files {
        let mut dir = test_file.parent();
        while let Some(d) = dir {
            let conftest = d.join("conftest.py");
            if path_is_file(&ws, &conftest) {
                graph
                    .edges
                    .entry(test_file.clone())
                    .or_default()
                    .insert(conftest);
            }
            if d.as_os_str().is_empty() {
                break;
            }
            dir = d.parent();
        }
    }
}

pub fn build_import_graph(root: &WorkspaceRoot) -> Result<ImportGraph, ParseError> {
    let workspace = &root.0;
    let roots = discover_python_source_roots(workspace);
    let mut graph = ImportGraph::default();
    for entry in WalkDir::new(workspace).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("py") {
            continue;
        }
        let rel = path
            .strip_prefix(workspace)
            .map_err(|e| ParseError::IoMessage(e.to_string()))?
            .to_path_buf();
        let source = match std::fs::read(path) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(s) => s,
                // Not UTF-8 (e.g. a latin-1 coding line): imports are ASCII, so read them
                // lossily, but the file stays unparseable since its contents are not certain.
                Err(e) => {
                    graph.unparseable.insert(rel.clone());
                    String::from_utf8_lossy(e.as_bytes()).into_owned()
                }
            },
            Err(_) => {
                graph.unparseable.insert(rel);
                continue;
            }
        };
        let imported = match imports_in_python_source(workspace, &roots, &rel, &source) {
            Ok(v) => v,
            Err(ParseError::SyntaxMessage(_)) => {
                graph.unparseable.insert(rel);
                continue;
            }
            Err(e) => return Err(e),
        };
        if !imported.is_empty() {
            graph.edges.insert(rel, imported);
        }
    }
    inject_conftest_edges(&mut graph, workspace);
    Ok(graph)
}

pub fn imports_in_python_source(
    workspace: &Path,
    roots: &[PathBuf],
    relative_file: &Path,
    source: &str,
) -> Result<BTreeSet<PathBuf>, ParseError> {
    let parsed = parse_module(source).map_err(|e| ParseError::SyntaxMessage(e.to_string()))?;
    let mut out = BTreeSet::new();
    walk_suite(parsed.suite(), workspace, roots, relative_file, &mut out);
    Ok(out)
}

fn walk_suite(
    suite: &Suite,
    workspace: &Path,
    roots: &[PathBuf],
    relative_file: &Path,
    out: &mut BTreeSet<PathBuf>,
) {
    for stmt in suite {
        match stmt {
            Stmt::Import(node) => {
                for alias in &node.names {
                    let name = alias.name.as_str();
                    let top = name.split('.').next().unwrap_or(name);
                    if !is_stdlib(top) {
                        if let Some(path) = resolve_python_absolute_module_from(
                            workspace,
                            roots,
                            Some(relative_file),
                            name,
                        ) {
                            out.insert(path);
                        }
                    }
                }
            }
            Stmt::ImportFrom(node) => {
                let module = node.module.as_deref().unwrap_or("");
                if node.level > 0 || !module.is_empty() {
                    if let Some(path) =
                        resolve_relative_import(workspace, roots, relative_file, module, node.level)
                    {
                        out.insert(path);
                    }
                }
                if !node.names.is_empty() {
                    let prefix = if node.level > 0 {
                        relative_parent_module(relative_file, node.level, module)
                    } else {
                        module.to_string()
                    };
                    for alias in &node.names {
                        if alias.name.as_str() == "*" {
                            continue;
                        }
                        let full = if prefix.is_empty() {
                            alias.name.to_string()
                        } else {
                            format!("{}.{}", prefix, alias.name)
                        };
                        let top = full.split('.').next().unwrap_or(full.as_str());
                        if is_stdlib(top) {
                            continue;
                        }
                        if let Some(path) = resolve_python_absolute_module_from(
                            workspace,
                            roots,
                            Some(relative_file),
                            &full,
                        ) {
                            out.insert(path);
                        } else if node.level > 0 {
                            if let Some(path) = resolve_relative_import(
                                workspace,
                                roots,
                                relative_file,
                                &full,
                                node.level,
                            ) {
                                out.insert(path);
                            }
                        }
                    }
                }
            }
            Stmt::FunctionDef(f) => walk_suite(&f.body, workspace, roots, relative_file, out),
            Stmt::ClassDef(c) => walk_suite(&c.body, workspace, roots, relative_file, out),
            Stmt::If(i) => {
                walk_suite(&i.body, workspace, roots, relative_file, out);
                for clause in &i.elif_else_clauses {
                    walk_suite(&clause.body, workspace, roots, relative_file, out);
                }
            }
            _ => {}
        }
    }
}

fn relative_parent_module(relative_file: &Path, level: u32, module: &str) -> String {
    let mut dotted = module.replace('/', ".");
    if level > 0 {
        let mut dir = relative_file.parent().unwrap_or(Path::new(""));
        for _ in 1..level {
            if let Some(parent) = dir.parent() {
                dir = parent;
            }
        }
        if let Some(stem) = dir.file_name().and_then(|s| s.to_str()) {
            if !stem.is_empty() && !dotted.is_empty() {
                dotted = format!("{stem}.{dotted}");
            } else if !stem.is_empty() {
                dotted = stem.to_string();
            }
        }
    }
    dotted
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn absolute_import_under_discovered_root() {
        let tmp = TempDir::new().unwrap();
        let app = tmp.path().join("apps/foo/pkg/lib/x.py");
        fs::create_dir_all(app.parent().unwrap()).unwrap();
        fs::write(&app, "VALUE = 1\n").unwrap();
        fs::write(tmp.path().join("apps/foo/pyproject.toml"), "[project]\n").unwrap();

        let roots = discover_python_source_roots(tmp.path());
        assert!(roots.iter().any(|r| r == Path::new("apps/foo")));

        fs::create_dir_all(tmp.path().join("apps/foo/tests")).unwrap();
        let consumer = PathBuf::from("apps/foo/tests/test_x.py");
        fs::write(
            tmp.path().join("apps/foo/tests/test_x.py"),
            "import pkg.lib.x\n",
        )
        .unwrap();
        let graph = build_import_graph(&WorkspaceRoot(tmp.path().to_path_buf())).unwrap();
        let imports = graph.edges.get(&consumer).expect("test file present");
        assert!(imports.contains(&PathBuf::from("apps/foo/pkg/lib/x.py")));
    }

    #[test]
    fn conftest_on_path_to_test() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("tests/unit")).unwrap();
        fs::write(tmp.path().join("tests/conftest.py"), "import pytest\n").unwrap();
        fs::write(tmp.path().join("tests/unit/conftest.py"), "import pytest\n").unwrap();
        fs::write(
            tmp.path().join("tests/unit/test_a.py"),
            "def test_a(): pass\n",
        )
        .unwrap();

        let graph = build_import_graph(&WorkspaceRoot(tmp.path().to_path_buf())).unwrap();
        let test = PathBuf::from("tests/unit/test_a.py");
        let imports = graph.edges.get(&test).expect("test file");
        assert!(imports.contains(&PathBuf::from("tests/unit/conftest.py")));
        assert!(imports.contains(&PathBuf::from("tests/conftest.py")));
    }

    #[test]
    fn from_pkg_import_submodule_resolves() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("pkg/sub")).unwrap();
        fs::write(tmp.path().join("pkg/__init__.py"), "").unwrap();
        fs::write(tmp.path().join("pkg/sub/__init__.py"), "").unwrap();
        fs::write(tmp.path().join("consumer.py"), "from pkg import sub\n").unwrap();

        let graph = build_import_graph(&WorkspaceRoot(tmp.path().to_path_buf())).unwrap();
        let imports = graph.edges.get(&PathBuf::from("consumer.py")).unwrap();
        assert!(imports.contains(&PathBuf::from("pkg/sub/__init__.py")));
    }
}
