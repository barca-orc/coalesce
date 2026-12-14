//! Graph elimination and suspect ranking (probe order only; not sufficient to reject alone).

use crate::case::{BatchBlameCase, PullRequestMeta};
use crate::test_id::pytest_node_ids_match;
use coalesce_parser::failure_entry_file;
use coalesce_parser::{FailureKind, FailureReference, ImportGraph};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};

/// Hand-tuned weights (do not fit on the 48-case corpus).
const W_REACHABLE_FILE: f64 = 12.0;
const W_SHORTEST_PATH: f64 = 8.0;
const W_TOUCHES_FAILING_TEST: f64 = 40.0;
const W_LOG_PATH_OWNER: f64 = 35.0;
const W_UNMODELED_CHANGE: f64 = 6.0;
const W_UNPARSEABLE_FILE: f64 = 45.0;
const W_HUB_INBOUND: f64 = 4.0;

#[derive(Clone, Debug, PartialEq)]
pub struct PrRankDetail {
    pub pr: u64,
    pub score: f64,
    pub reasons: Vec<String>,
}

pub struct EliminationRankInput<'a> {
    pub case: &'a BatchBlameCase,
    pub failure: &'a FailureReference,
    pub failure_raw: &'a str,
    pub graph: &'a ImportGraph,
    pub reachable_files: &'a BTreeSet<PathBuf>,
    pub log_path_prs: &'a [u64],
}

/// PRs the graph cannot rule out, ordered by descending score.
pub fn rank_suspects_after_elimination(
    input: &EliminationRankInput<'_>,
) -> (Vec<u64>, Vec<u64>, Vec<PrRankDetail>) {
    let entry = failure_entry_file(input.failure).map(|p| p.to_path_buf());
    let mut eliminated = Vec::new();
    let mut scores: HashMap<u64, (f64, Vec<String>)> = HashMap::new();

    for &pr in &input.case.arming_order {
        let Some(meta) = input.case.prs.iter().find(|p| p.number == pr) else {
            continue;
        };
        if should_eliminate_pr(meta, input, entry.as_deref()) {
            eliminated.push(pr);
            continue;
        }
        let (score, reasons) = score_pr(meta, input, entry.as_deref());
        scores.insert(pr, (score, reasons));
    }

    let mut ranked: Vec<PrRankDetail> = scores
        .into_iter()
        .map(|(pr, (score, reasons))| PrRankDetail { pr, score, reasons })
        .collect();
    ranked.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.pr.cmp(&a.pr))
    });
    let suspect_prs: Vec<u64> = ranked.iter().map(|r| r.pr).collect();
    eliminated.sort();
    (suspect_prs, eliminated, ranked)
}

fn should_eliminate_pr(
    meta: &PullRequestMeta,
    input: &EliminationRankInput<'_>,
    entry: Option<&Path>,
) -> bool {
    let Some(entry) = entry else {
        return false;
    };
    if meta.changed_files.is_empty() {
        return false;
    }
    if solo_on_tip_failed_for(meta.number, input) {
        return false;
    }
    if meta
        .changed_files
        .iter()
        .any(|f| is_unmodeled_change_path(f) || input.graph.unparseable.contains(f))
    {
        return false;
    }
    if keep_pr_off_import_graph(meta, input, Some(entry)) {
        return false;
    }
    if input.log_path_prs.contains(&meta.number) {
        return false;
    }
    if meta
        .changed_files
        .iter()
        .any(|changed| input.reachable_files.contains(changed))
    {
        return false;
    }
    if failure_may_read_paths_from_disk(entry)
        && meta.changed_files.iter().any(|f| {
            f.starts_with("docs/")
                || is_unmodeled_change_path(f)
                || (f.starts_with("tests/")
                    && f.extension().is_some_and(|e| e == "py")
                    && f != entry
                    && !input.case.base_fixture_files.contains(f))
        })
    {
        return false;
    }
    true
}

/// PRs that can affect a failure without an import edge (docs on disk, new test files, shards).
fn keep_pr_off_import_graph(
    meta: &PullRequestMeta,
    input: &EliminationRankInput<'_>,
    entry: Option<&Path>,
) -> bool {
    let failure = input.failure;
    if failure.kind == FailureKind::Shard {
        return meta.changed_files.iter().any(|f| f.starts_with("tests/"));
    }
    let Some(entry) = entry else {
        return false;
    };
    meta.changed_files.iter().any(|f| {
        if failure_may_read_paths_from_disk(entry)
            && (f.starts_with("docs/") || f == Path::new("README.md"))
        {
            return true;
        }
        if entry.starts_with("tests/smoke/") {
            let ext = f.extension().and_then(|e| e.to_str()).unwrap_or_default();
            if f.starts_with("proxy/") || matches!(ext, "conf" | "yaml" | "yml" | "json") {
                return true;
            }
        }
        if f.starts_with("tests/") && f.extension().is_some_and(|e| e == "py") && f != entry {
            if lossy_manifest_failure(entry) {
                return !input.case.base_fixture_files.contains(f);
            }
            return false;
        }
        false
    })
}

fn solo_on_tip_failed_for(pr: u64, input: &EliminationRankInput<'_>) -> bool {
    input
        .case
        .observed
        .solo_on_tip_failed
        .get(&pr)
        .is_some_and(|failures| {
            failures
                .iter()
                .any(|f| pytest_node_ids_match(f, input.failure_raw))
        })
}

fn lossy_manifest_failure(entry: &Path) -> bool {
    entry.to_string_lossy().contains("manifest")
}

fn failure_may_read_paths_from_disk(entry: &Path) -> bool {
    let lossy = entry.to_string_lossy();
    lossy.contains("manifest")
        || lossy.contains("licen")
        || lossy.contains("/docs/")
        || lossy.ends_with("/README.md")
        || lossy.contains("states")
}

pub fn is_unmodeled_change_path(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_lowercase();
    let lossy = path.to_string_lossy().to_lowercase();
    matches!(
        name.as_str(),
        "pyproject.toml"
            | "poetry.lock"
            | "uv.lock"
            | "pdm.lock"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "cargo.lock"
            | "go.sum"
            | "pipfile"
            | "pipfile.lock"
            | "setup.cfg"
            | "pytest.ini"
            | "tox.ini"
            | "conftest.py"
            | ".gitlab-ci.yml"
    ) || name.ends_with(".lock")
        || lossy.contains(".github/workflows/")
        || lossy.contains("/migrations/")
        || lossy.ends_with(".sql")
        || name.ends_with(".json") && path.starts_with("tests/")
}

fn score_pr(
    meta: &PullRequestMeta,
    input: &EliminationRankInput<'_>,
    entry: Option<&Path>,
) -> (f64, Vec<String>) {
    let mut score = 0.0;
    let mut reasons = Vec::new();
    let mut reachable_hits = 0u32;
    for file in &meta.changed_files {
        if input.reachable_files.contains(file) {
            reachable_hits += 1;
            score += W_REACHABLE_FILE;
        }
        if is_unmodeled_change_path(file) {
            score += W_UNMODELED_CHANGE;
            reasons.push(format!("unmodeled change: {}", file.display()));
        }
        if input.graph.unparseable.contains(file) {
            score += W_UNPARSEABLE_FILE;
            reasons.push(format!("unparseable source: {}", file.display()));
        }
        let inbound = inbound_importer_count(input.graph, file);
        if inbound > 0 {
            let bonus = W_HUB_INBOUND * inbound as f64;
            score += bonus;
            reasons.push(format!(
                "{inbound} file(s) import this module (+{bonus:.0})"
            ));
        }
        if entry.is_some_and(|e| file == e) {
            score += W_TOUCHES_FAILING_TEST;
            reasons.push(format!("changes failing test file {}", file.display()));
        }
    }
    if reachable_hits > 0 {
        reasons.push(format!(
            "{reachable_hits} changed file(s) on reachable paths (+{:.0})",
            reachable_hits as f64 * W_REACHABLE_FILE
        ));
    }
    if input.log_path_prs.contains(&meta.number) {
        score += W_LOG_PATH_OWNER;
        reasons.push("log names a path owned by this PR".into());
    }
    if let Some(entry) = entry {
        if let Some(dist) = shortest_path_len(&input.graph.edges, entry, meta) {
            let path_bonus = W_SHORTEST_PATH * (1.0 / (1.0 + dist as f64));
            score += path_bonus;
            reasons.push(format!(
                "shortest graph hop distance {dist} (+{path_bonus:.1})"
            ));
        }
    }
    if score == 0.0 {
        reasons.push("kept as suspect (not eliminated); no positive signals".into());
    }
    (score, reasons)
}

fn inbound_importer_count(graph: &ImportGraph, target: &Path) -> usize {
    graph
        .edges
        .iter()
        .filter(|(_, deps)| deps.contains(target))
        .count()
}

fn shortest_path_len(
    graph_edges: &BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    entry: &Path,
    meta: &PullRequestMeta,
) -> Option<u32> {
    let mut best = None;
    for target in &meta.changed_files {
        if let Some(d) = bfs_distance(graph_edges, entry, target) {
            best = Some(best.map_or(d, |b: u32| b.min(d)));
        }
    }
    best
}

pub fn bfs_distance(
    edges: &BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    from: &Path,
    to: &Path,
) -> Option<u32> {
    if from == to {
        return Some(0);
    }
    let start = from.to_path_buf();
    let goal = to.to_path_buf();
    let mut seen = BTreeSet::from([start.clone()]);
    let mut queue = VecDeque::from([(start, 0u32)]);
    while let Some((node, dist)) = queue.pop_front() {
        let Some(nexts) = edges.get(&node) else {
            continue;
        };
        for n in nexts {
            if n == &goal {
                return Some(dist + 1);
            }
            if seen.insert(n.clone()) {
                queue.push_back((n.clone(), dist + 1));
            }
        }
    }
    None
}

pub fn expected_isolation_runs(n_suspects: usize) -> f64 {
    if n_suspects <= 1 {
        return 0.0;
    }
    n_suspects as f64
}

pub fn expected_halving_runs(n_suspects: usize) -> f64 {
    if n_suspects <= 1 {
        return 0.0;
    }
    (n_suspects as f64).log2().ceil()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmodeled_lock_file_not_eliminated() {
        assert!(is_unmodeled_change_path(Path::new("poetry.lock")));
        assert!(is_unmodeled_change_path(Path::new("requirements.lock")));
    }

    #[test]
    fn halving_vs_rank_order_runs() {
        assert!(expected_halving_runs(8) < expected_isolation_runs(8));
    }
}
