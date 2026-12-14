use crate::case::BatchBlameCase;
use crate::failure_paths::file_index_for_case;
use crate::graph_rank::{rank_suspects_after_elimination, EliminationRankInput, PrRankDetail};
use crate::log_blame::log_implicated_prs;
use crate::path_literals::{disk_reads_named_in, DiskReads};
use coalesce_parser::failure_entry_file;
use coalesce_parser::parse_failure_reference;
use coalesce_parser::FailureKind;
use coalesce_parser::ImportGraph;
use coalesce_parser::WorkspaceRoot;
use coalesce_parser_python::{
    build_import_graph as python_imports, discover_python_source_roots,
    import_targets_including_missing,
};
use coalesce_parser_typescript::build_import_graph as typescript_imports;
use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct BlameResult {
    pub failure: String,
    /// Suspects after graph elimination, highest rank first (bisect order).
    pub implicated_prs: Vec<u64>,
    pub eliminated_prs: Vec<u64>,
    pub rank_details: Vec<PrRankDetail>,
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
    let file_index = file_index_for_case(workspace);
    let log_prs = if case.observed.log_excerpt.is_empty() {
        Vec::new()
    } else {
        log_implicated_prs(&case.observed.log_excerpt, case)
    };
    let mut results = Vec::new();
    for raw in &case.observed.batch_failed {
        let reference = parse_failure_reference(raw);
        results.push(blame_row_for_failure(
            workspace,
            case,
            case.language.as_str(),
            &graph,
            &reference,
            raw,
            &file_index,
            &log_prs,
        )?);
    }
    Ok(results)
}

pub fn apply_log_to_blame_ranks(
    workspace: &Path,
    case: &BatchBlameCase,
    blamed: &mut [BlameResult],
    log_text: &str,
) -> Result<(), coalesce_parser::ParseError> {
    if log_text.is_empty() {
        return Ok(());
    }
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
    refresh_blame_ranks_from_log(blamed, workspace, case, &graph, log_text);
    Ok(())
}

/// Re-score suspects after log overlay (path tokens in CI log).
fn refresh_blame_ranks_from_log(
    blamed: &mut [BlameResult],
    workspace: &Path,
    case: &BatchBlameCase,
    graph: &ImportGraph,
    log_text: &str,
) {
    if log_text.is_empty() {
        return;
    }
    let file_index = file_index_for_case(workspace);
    let log_prs = log_implicated_prs(log_text, case);
    for row in blamed {
        let reference = parse_failure_reference(&row.failure);
        let entry = failure_entry_file(&reference);
        let Ok(reach) = transitive_reachable_files(
            workspace,
            case.language.as_str(),
            graph,
            entry,
            &file_index,
        ) else {
            continue;
        };
        if entry.is_none() {
            continue;
        }
        let disk = disk_reads_named_in(workspace, &reach);
        let input = EliminationRankInput {
            case,
            failure: &reference,
            failure_raw: &row.failure,
            graph,
            reachable_files: &reach,
            disk_reads: &disk,
            log_path_prs: &log_prs,
        };
        let (suspects, eliminated, details) = rank_suspects_after_elimination(&input);
        row.implicated_prs = suspects;
        row.eliminated_prs = eliminated;
        row.rank_details = details;
    }
}

#[allow(clippy::too_many_arguments)]
fn blame_row_for_failure(
    workspace: &Path,
    case: &BatchBlameCase,
    language: &str,
    graph: &ImportGraph,
    reference: &coalesce_parser::FailureReference,
    failure_raw: &str,
    file_index: &std::collections::BTreeMap<std::path::PathBuf, ()>,
    log_path_prs: &[u64],
) -> Result<BlameResult, coalesce_parser::ParseError> {
    let Some(entry) = failure_entry_file(reference) else {
        if reference.kind == FailureKind::Shard {
            let reachable = BTreeSet::new();
            let input = EliminationRankInput {
                case,
                failure: reference,
                failure_raw,
                graph,
                reachable_files: &reachable,
                disk_reads: &DiskReads::default(),
                log_path_prs,
            };
            let (suspects, eliminated, details) = rank_suspects_after_elimination(&input);
            return Ok(BlameResult {
                failure: failure_raw.to_string(),
                implicated_prs: suspects,
                eliminated_prs: eliminated,
                rank_details: details,
            });
        }
        return Ok(BlameResult {
            failure: failure_raw.to_string(),
            implicated_prs: case.arming_order.clone(),
            eliminated_prs: Vec::new(),
            rank_details: Vec::new(),
        });
    };
    let entry = entry.to_path_buf();
    let reachable =
        transitive_reachable_files(workspace, language, graph, Some(&entry), file_index)?;
    let disk = disk_reads_named_in(workspace, &reachable);
    let input = EliminationRankInput {
        case,
        failure: reference,
        failure_raw,
        graph,
        reachable_files: &reachable,
        disk_reads: &disk,
        log_path_prs,
    };
    let (suspects, eliminated, details) = rank_suspects_after_elimination(&input);
    Ok(BlameResult {
        failure: failure_raw.to_string(),
        implicated_prs: suspects,
        eliminated_prs: eliminated,
        rank_details: details,
    })
}

fn transitive_reachable_files(
    workspace: &Path,
    language: &str,
    graph: &ImportGraph,
    entry: Option<&Path>,
    file_index: &std::collections::BTreeMap<std::path::PathBuf, ()>,
) -> Result<BTreeSet<PathBuf>, coalesce_parser::ParseError> {
    let Some(entry) = entry else {
        return Ok(BTreeSet::new());
    };
    let mut files = graph.closure_from(entry);
    if language != "python" {
        return Ok(files);
    }
    let roots = discover_python_source_roots(workspace);
    let mut queue: VecDeque<PathBuf> = files.iter().cloned().collect();
    while let Some(rel) = queue.pop_front() {
        let path = workspace.join(&rel);
        let Ok(source) = std::fs::read_to_string(&path) else {
            continue;
        };
        let imported = import_targets_including_missing(workspace, &roots, &rel, &source)?;
        for target in imported {
            if files.insert(target.clone()) {
                queue.push_back(target);
            }
        }
    }
    let _ = file_index;
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::case::{BatchBlameCase, ObservedFailures, PullRequestMeta};
    use tempfile::tempdir;

    #[test]
    fn transitive_reach_includes_deleted_module_owner() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("tests")).unwrap();
        std::fs::write(
            root.join("tests/test_reef.py"),
            "from tidepool import coral\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("tidepool")).unwrap();
        std::fs::write(root.join("tidepool/__init__.py"), "").unwrap();
        let case = BatchBlameCase {
            id: "t".into(),
            language: "python".into(),
            summary: String::new(),
            arming_order: vec![96],
            prs: vec![PullRequestMeta {
                number: 96,
                title: String::new(),
                changed_files: vec![PathBuf::from("tidepool/coral.py")],
            }],
            observed: ObservedFailures {
                batch_failed: vec!["tests/test_reef.py".into()],
                ..Default::default()
            },
            materialize: Default::default(),
            base_fixture_files: Default::default(),
        };
        let blamed = blame_by_imports(root, &case).expect("blame");
        assert!(blamed[0].implicated_prs.contains(&96));
    }
}
