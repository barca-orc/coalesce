//! Resolve CI failure strings against materialized workspace roots.

use coalesce_parser::{failure_entry_file, parse_failure_reference};
use std::path::{Path, PathBuf};

pub fn normalize_failure_ids(workspace: &Path, language: &str, failures: &mut [String]) {
    if language != "python" {
        return;
    }
    let roots = coalesce_parser_python::discover_python_source_roots(workspace);
    for raw in failures.iter_mut() {
        let reference = parse_failure_reference(raw);
        let Some(entry) = failure_entry_file(&reference) else {
            continue;
        };
        let entry = entry.to_path_buf();
        if workspace.join(&entry).is_file() {
            continue;
        }
        for root in &roots {
            let candidate = if root.as_os_str().is_empty() {
                entry.clone()
            } else {
                root.join(&entry)
            };
            if workspace.join(&candidate).is_file() {
                *raw = candidate.to_string_lossy().into_owned();
                break;
            }
        }
    }
}

pub fn file_index_for_case(
    workspace: &Path,
) -> std::collections::BTreeMap<PathBuf, ()> {
    let mut index = std::collections::BTreeMap::new();
    for entry in walkdir::WalkDir::new(workspace)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
    {
        if let Ok(rel) = entry.path().strip_prefix(workspace) {
            index.insert(rel.to_path_buf(), ());
        }
    }
    index
}

/// Cheap existence check using a pre-built index (replay corpus hot path).
pub fn path_exists_in_index(index: &std::collections::BTreeMap<PathBuf, ()>, path: &Path) -> bool {
    index.contains_key(path)
}