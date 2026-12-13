use crate::case::BatchBlameCase;
use crate::failure_paths::file_index_for_case;
use crate::materialize::file_to_pr_map;
use coalesce_parser::failure_entry_file;
use coalesce_parser::parse_failure_reference;
use coalesce_parser::ImportGraph;
use coalesce_parser::WorkspaceRoot;
use coalesce_parser_python::{
    build_import_graph as python_imports, discover_python_source_roots,
    import_targets_including_missing,
};
use coalesce_parser_typescript::build_import_graph as typescript_imports;
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameResult {
    pub failure: String,
    pub implicated_prs: Vec<u64>,
}

pub fn blame_by_imports(
    workspace: &Path,
    case: &BatchBlameCase,
) -> Result<Vec<BlameResult>, coalesce_parser::ParseError> {
    let root = WorkspaceRoot(workspace.to_path_buf());
    let graph = match case.language.as_str() {
        "python" => python_imports(&root)?,
        "typescript" => typescript_imports(&root)?,
        other => {
            return Err(coalesce_parser::ParseError::UnknownLanguage {
                language: other.to_string(),
            })
        }
    };
    let owners = file_to_pr_map(case);
    let file_index = file_index_for_case(workspace);
    let mut results = Vec::new();
    for raw in &case.observed.batch_failed {
        let reference = parse_failure_reference(raw);
        let implicated = implicate_prs(
            workspace,
            case.language.as_str(),
            &graph,
            &reference,
            &owners,
            &file_index,
        )?;
        results.push(BlameResult {
            failure: raw.clone(),
            implicated_prs: implicated.into_iter().collect(),
        });
    }
    Ok(results)
}

fn implicate_prs(
    workspace: &Path,
    language: &str,
    graph: &ImportGraph,
    failure: &coalesce_parser::FailureReference,
    owners: &std::collections::BTreeMap<std::path::PathBuf, u64>,
    file_index: &std::collections::BTreeMap<std::path::PathBuf, ()>,
) -> Result<BTreeSet<u64>, coalesce_parser::ParseError> {
    let Some(entry) = failure_entry_file(failure) else {
        return Ok(BTreeSet::new());
    };
    let entry = entry.to_path_buf();
    let closure = graph.closure_from(&entry);
    let mut prs = BTreeSet::new();
    for file in closure {
        if !file_index.contains_key(&file) {
            if let Some(pr) = owners.get(&file) {
                prs.insert(*pr);
            }
            continue;
        }
        if let Some(pr) = owners.get(&file) {
            prs.insert(*pr);
        }
    }
    if file_index.contains_key(&entry) {
        if let Some(pr) = owners.get(&entry) {
            prs.insert(*pr);
        }
    }
    if language == "python" {
        implicate_deleted_python_imports(workspace, &entry, owners, file_index, &mut prs)?;
    }
    Ok(prs)
}

fn implicate_deleted_python_imports(
    workspace: &Path,
    entry: &Path,
    owners: &std::collections::BTreeMap<std::path::PathBuf, u64>,
    file_index: &std::collections::BTreeMap<std::path::PathBuf, ()>,
    prs: &mut BTreeSet<u64>,
) -> Result<(), coalesce_parser::ParseError> {
    let path = workspace.join(entry);
    let Ok(source) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    let roots = discover_python_source_roots(workspace);
    let imported = import_targets_including_missing(workspace, &roots, entry, &source)?;
    for file in imported {
        if file_index.contains_key(&file) {
            continue;
        }
        if let Some(pr) = owners.get(&file) {
            prs.insert(*pr);
        }
    }
    Ok(())
}
