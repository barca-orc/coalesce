use crate::case::BatchBlameCase;
use crate::failure_paths::{file_index_for_case, resolve_failure_entry};
use crate::graph_rank::{rank_suspects_after_elimination, EliminationRankInput, PrRankDetail};
use crate::log_blame::{log_implicated_prs, log_strong_prs};
use crate::path_literals::{disk_reads_named_in, DiskReads};
use coalesce_parser::parse_failure_reference;
use coalesce_parser::FailureKind;
use coalesce_parser::ImportGraph;
use coalesce_parser::WorkspaceRoot;
use coalesce_parser_python::{
    build_import_graph as python_imports, defines_pytest_node, discover_python_source_roots,
    import_targets_including_missing,
};
use coalesce_parser_rust::build_import_graph as rust_imports;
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
    let graph = workspace_graph(workspace, &case.language)?;
    let file_index = file_index_for_case(workspace);
    let log_prs = if case.observed.log_excerpt.is_empty() {
        Vec::new()
    } else {
        log_implicated_prs(&case.observed.log_excerpt, case)
    };
    let log_strong = log_strong_prs(&case.observed.log_excerpt, case);
    let mut results = Vec::new();
    for raw in &case.observed.batch_failed {
        results.push(blame_row_for_failure(
            workspace,
            case,
            &graph,
            raw,
            &file_index,
            &log_prs,
            &log_strong,
        ));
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
    let graph = workspace_graph(workspace, &case.language)?;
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
    let log_strong = log_strong_prs(log_text, case);
    for row in blamed {
        *row = blame_row_for_failure(
            workspace,
            case,
            graph,
            &row.failure,
            &file_index,
            &log_prs,
            &log_strong,
        );
    }
}

fn blame_row_for_failure(
    workspace: &Path,
    case: &BatchBlameCase,
    graph: &ImportGraph,
    failure_raw: &str,
    file_index: &std::collections::BTreeMap<std::path::PathBuf, ()>,
    log_path_prs: &[u64],
    log_strong: &std::collections::BTreeMap<u64, f64>,
) -> BlameResult {
    let mut reference = parse_failure_reference(failure_raw);
    if reference.kind == FailureKind::Unknown {
        return BlameResult {
            failure: failure_raw.to_string(),
            implicated_prs: case.arming_order.clone(),
            eliminated_prs: Vec::new(),
            rank_details: Vec::new(),
        };
    }
    reference.test_file = reference
        .test_file
        .as_deref()
        .and_then(|path| resolve_failure_entry(workspace, file_index, path))
        .map(Path::to_path_buf);
    let (reachable, disk) = reference
        .test_file
        .as_deref()
        .map(|entry| reach_and_disk_reads(workspace, graph, entry, file_index))
        .unwrap_or_default();
    let failure_resolved = reference.test_file.as_deref().is_some_and(|file| {
        if file.extension().is_none_or(|ext| ext != "py") {
            return true;
        }
        let Some((_, node)) = coalesce_parser::pytest_base_id(failure_raw).split_once("::") else {
            return true;
        };
        std::fs::read_to_string(workspace.join(file))
            .is_ok_and(|source| defines_pytest_node(&source, node))
    });
    let input = EliminationRankInput {
        workspace,
        case,
        failure: &reference,
        failure_raw,
        failure_resolved,
        graph,
        reachable_files: &reachable,
        disk_reads: &disk,
        log_path_prs,
        log_strong,
    };
    let (suspects, eliminated, details) = rank_suspects_after_elimination(&input);
    BlameResult {
        failure: failure_raw.to_string(),
        implicated_prs: suspects,
        eliminated_prs: eliminated,
        rank_details: details,
    }
}

/// One graph over every language in the tree: a test in one language may run code in another.
fn workspace_graph(
    workspace: &Path,
    language: &str,
) -> Result<ImportGraph, coalesce_parser::ParseError> {
    if !matches!(language, "python" | "typescript") {
        return Err(coalesce_parser::ParseError::UnknownLanguage {
            language: language.to_string(),
        });
    }
    let root = WorkspaceRoot(workspace.to_path_buf());
    let mut graph = python_imports(&root)?;
    graph.merge(typescript_imports(&root)?);
    graph.merge(rust_imports(&root)?);
    Ok(graph)
}

/// Files the failing test can reach, and what they read from disk.
///
/// Import closure, plus Python imports of modules missing from the tree, plus every file a
/// reachable file names by path, followed into its own imports until nothing new appears.
fn reach_and_disk_reads(
    workspace: &Path,
    graph: &ImportGraph,
    entry: &Path,
    file_index: &std::collections::BTreeMap<std::path::PathBuf, ()>,
) -> (BTreeSet<PathBuf>, DiskReads) {
    let roots = discover_python_source_roots(workspace);
    let mut reach: BTreeSet<PathBuf> = BTreeSet::new();
    let mut frontier = vec![entry.to_path_buf()];
    loop {
        let mut queue: VecDeque<PathBuf> = VecDeque::new();
        for start in frontier.drain(..) {
            for f in graph.closure_from(&start) {
                if reach.insert(f.clone()) {
                    queue.push_back(f);
                }
            }
        }
        while let Some(rel) = queue.pop_front() {
            if rel.extension().is_none_or(|e| e != "py") {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(workspace.join(&rel)) else {
                continue;
            };
            let Ok(imported) = import_targets_including_missing(workspace, &roots, &rel, &source)
            else {
                continue;
            };
            for target in imported {
                for f in graph.closure_from(&target) {
                    if reach.insert(f.clone()) {
                        queue.push_back(f);
                    }
                }
            }
        }
        let disk = disk_reads_named_in(workspace, &reach);
        frontier = file_index
            .keys()
            .filter(|f| !reach.contains(*f) && disk.paths.iter().any(|p| f.starts_with(p)))
            .cloned()
            .collect();
        if frontier.is_empty() {
            return (reach, disk);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::case::{BatchBlameCase, ObservedFailures, PullRequestMeta};
    use tempfile::tempdir;

    #[test]
    fn log_rank_keeps_prs_when_the_file_or_test_node_cannot_be_resolved() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("app/tests")).unwrap();
        std::fs::write(
            root.join("app/tests/test_jobs.py"),
            "def test_real(): pass\n",
        )
        .unwrap();
        let mut case = BatchBlameCase {
            id: "log-path".into(),
            language: "python".into(),
            summary: String::new(),
            arming_order: vec![1],
            prs: vec![PullRequestMeta {
                number: 1,
                title: String::new(),
                changed_files: vec![PathBuf::from("app/jobs.py")],
            }],
            observed: ObservedFailures::default(),
            materialize: Default::default(),
            base_fixture_files: Default::default(),
            file_changes: Default::default(),
        };
        let real = "tests/test_jobs.py::test_real[spread[0] big]";
        let check = |case: &mut BatchBlameCase, name: &str, expected: &[u64]| {
            case.observed.batch_failed = vec![name.into()];
            case.observed.log_excerpt = format!("FAILED {name} - assertion");
            let mut blamed = blame_by_imports(root, case).unwrap();
            assert_eq!(blamed[0].eliminated_prs, expected);
            apply_log_to_blame_ranks(root, case, &mut blamed, &case.observed.log_excerpt).unwrap();
            assert_eq!(blamed[0].eliminated_prs, expected);
            assert_eq!(blamed[0].failure, name);
        };
        check(&mut case, real, &[1]);
        check(&mut case, "tests/test_jobs.py::test_missing", &[]);
        check(&mut case, "tests/missing_test.py::test_real", &[]);
        std::fs::create_dir_all(root.join("other/tests")).unwrap();
        std::fs::write(
            root.join("other/tests/test_jobs.py"),
            "def test_real(): pass\n",
        )
        .unwrap();
        check(&mut case, real, &[]);
    }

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
            file_changes: Default::default(),
        };
        let blamed = blame_by_imports(root, &case).expect("blame");
        assert!(blamed[0].implicated_prs.contains(&96));
    }
}
