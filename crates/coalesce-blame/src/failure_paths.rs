//! Resolve CI failure strings against materialized workspace roots.

use coalesce_parser::{failure_entry_file, normalize_path, parse_failure_reference};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub fn normalize_failure_ids(workspace: &Path, language: &str, failures: &mut [String]) {
    if language != "python" {
        return;
    }
    let index = file_index_for_case(workspace);
    for raw in failures {
        normalize_failure_id(workspace, &index, raw);
    }
}

/// Resolve the path portion without changing a pytest test name or parameter.
pub fn normalize_failure_id(workspace: &Path, index: &BTreeMap<PathBuf, ()>, raw: &mut String) {
    let reference = parse_failure_reference(raw);
    let Some(entry) = failure_entry_file(&reference) else {
        return;
    };
    let path = resolve_failure_entry(workspace, index, entry).unwrap_or(entry);
    if let Some((_, selector)) = reference
        .vitest_test
        .as_deref()
        .and_then(|id| id.split_once(" > "))
    {
        *raw = format!("{} > {selector}", path.display());
    } else if path != entry {
        *raw = match raw.split_once("::") {
            Some((_, node)) => format!("{}::{node}", path.display()),
            None => path.to_string_lossy().into_owned(),
        };
    }
}

/// Match a reported path to a unique source file, including logs relative to a package root.
pub(crate) fn resolve_failure_entry<'a>(
    workspace: &Path,
    index: &'a BTreeMap<PathBuf, ()>,
    path: &Path,
) -> Option<&'a Path> {
    if path
        .components()
        .any(|component| component == std::path::Component::ParentDir)
        || !matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("py" | "ts" | "tsx" | "mts" | "rs")
        )
    {
        return None;
    }
    let path = normalize_path(path);
    if let Ok(relative) = path.strip_prefix(workspace) {
        return index
            .get_key_value(relative)
            .map(|(path, _)| path.as_path());
    }
    let mut matches = index.keys().filter(|candidate| {
        if path.is_absolute() {
            candidate.components().count() >= 2 && path.ends_with(candidate)
        } else {
            candidate.ends_with(&path)
        }
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first.as_path())
}

pub fn file_index_for_case(workspace: &Path) -> std::collections::BTreeMap<PathBuf, ()> {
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
