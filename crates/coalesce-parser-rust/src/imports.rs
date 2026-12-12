use coalesce_parser::{ImportGraph, ParseError, WorkspaceRoot};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use syn::{Item, ItemMod, UseTree};
use walkdir::WalkDir;

pub fn build_import_graph(root: &WorkspaceRoot) -> Result<ImportGraph, ParseError> {
    let mut graph = ImportGraph::default();
    for entry in WalkDir::new(&root.0).into_iter().filter_map(|e| e.ok()) {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let rel = path
            .strip_prefix(&root.0)
            .map_err(|e| ParseError::IoMessage(e.to_string()))?
            .to_path_buf();
        let source =
            std::fs::read_to_string(path).map_err(|e| ParseError::IoMessage(e.to_string()))?;
        let imported = imports_in_rust_source(&rel, &source)?;
        if !imported.is_empty() {
            graph.edges.insert(rel, imported);
        }
    }
    Ok(graph)
}

pub fn imports_in_rust_source(
    relative_file: &Path,
    source: &str,
) -> Result<BTreeSet<PathBuf>, ParseError> {
    let file = syn::parse_file(source).map_err(|e| ParseError::SyntaxMessage(e.to_string()))?;
    let mut out = BTreeSet::new();
    let crate_root = relative_file.parent().unwrap_or_else(|| Path::new(""));
    for item in file.items {
        match item {
            Item::Use(item_use) => collect_use_tree(crate_root, &item_use.tree, &mut out),
            Item::Mod(ItemMod {
                content: Some((_, items)),
                ..
            }) => {
                for inner in items {
                    if let Item::Use(item_use) = inner {
                        collect_use_tree(crate_root, &item_use.tree, &mut out);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

fn collect_use_tree(base: &Path, tree: &UseTree, out: &mut BTreeSet<PathBuf>) {
    match tree {
        UseTree::Path(use_path) => {
            if use_path.ident == "crate" || use_path.ident == "super" {
                if let UseTree::Name(name) = &*use_path.tree {
                    if let Some(resolved) = resolve_crate_relative(base, &name.ident.to_string()) {
                        out.insert(resolved);
                    }
                }
            }
        }
        UseTree::Name(_) | UseTree::Rename(_) | UseTree::Glob(_) => {}
        UseTree::Group(group) => {
            for item in &group.items {
                collect_use_tree(base, item, out);
            }
        }
    }
}

fn resolve_crate_relative(base: &Path, module: &str) -> Option<PathBuf> {
    let parts: Vec<_> = module.split("::").collect();
    let mut path = base.to_path_buf();
    for part in parts {
        path = path.join(part);
    }
    Some(path.with_extension("rs"))
}
