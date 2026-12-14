//! Graph elimination and suspect ranking (probe order only; not sufficient to reject alone).

use crate::case::{BatchBlameCase, FileChange, PullRequestMeta};
use crate::log_blame::{called_names, defines};
use crate::path_literals::DiskReads;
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
const W_REACHABLE_LINE: f64 = 2.0;
/// A changed file defines a function an error line calls, and the change can affect it.
const W_CALLED_SYMBOL: f64 = 30.0;
const MAX_COUNTED_LINES: usize = 10;

#[derive(Clone, Debug, PartialEq)]
pub struct PrRankDetail {
    pub pr: u64,
    pub score: f64,
    pub reasons: Vec<String>,
}

pub struct EliminationRankInput<'a> {
    /// The batch tree.
    pub workspace: &'a Path,
    pub case: &'a BatchBlameCase,
    pub failure: &'a FailureReference,
    pub failure_raw: &'a str,
    /// The failure names a workspace source file and any required test selector was resolved.
    pub failure_resolved: bool,
    pub graph: &'a ImportGraph,
    pub reachable_files: &'a BTreeSet<PathBuf>,
    /// What reachable sources read from disk by path literal or glob.
    pub disk_reads: &'a DiskReads,
    pub log_path_prs: &'a [u64],
    /// Innermost-frame and missing-module owners from the log, with weights.
    pub log_strong: &'a BTreeMap<u64, f64>,
}

/// PRs the graph cannot rule out, ordered by descending score.
pub fn rank_suspects_after_elimination(
    input: &EliminationRankInput<'_>,
) -> (Vec<u64>, Vec<u64>, Vec<PrRankDetail>) {
    let entry = failure_entry_file(input.failure).map(|p| p.to_path_buf());
    let reach_text: Vec<(PathBuf, String)> = input
        .reachable_files
        .iter()
        .filter_map(|f| {
            std::fs::read_to_string(input.workspace.join(f))
                .ok()
                .map(|t| (f.clone(), t))
        })
        .collect();
    let called: BTreeSet<String> = input
        .case
        .observed
        .log_excerpt
        .lines()
        .filter(|l| l.starts_with("E "))
        .flat_map(|l| called_names(l).into_iter().map(str::to_string))
        .collect();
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
        let (score, reasons) = score_pr(meta, input, entry.as_deref(), &reach_text, &called);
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
    if !input.failure_resolved || meta.changed_files.is_empty() {
        return false;
    }
    if solo_on_tip_failed_for(meta.number, input) {
        return false;
    }
    if meta.changed_files.iter().any(|f| {
        is_unmodeled_change_path(f)
            || input.graph.unparseable.contains(f)
            || input
                .disk_reads
                .affected_by(f, &input.case.base_fixture_files)
    }) {
        return false;
    }
    if input
        .reachable_files
        .iter()
        .any(|f| input.graph.unparseable.contains(f))
    {
        return false;
    }
    if meta
        .changed_files
        .iter()
        .any(|f| f != entry && is_test_file(f) && shares_a_module(input, f))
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
    let _ = entry;
    true
}

/// PRs that can affect a failure without an import edge (shards run every test file).
fn keep_pr_off_import_graph(
    meta: &PullRequestMeta,
    input: &EliminationRankInput<'_>,
    _entry: Option<&Path>,
) -> bool {
    if input.failure.kind == FailureKind::Shard {
        return meta.changed_files.iter().any(|f| f.starts_with("tests/"));
    }
    false
}

fn is_test_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    path.components()
        .any(|c| matches!(c.as_os_str().to_str(), Some("tests" | "test" | "__tests__")))
        || name.starts_with("test_")
        || name.ends_with("_test.py")
        || name.contains(".test.")
        || name.contains(".spec.")
}

/// Another test that imports a module the failing test reaches can leave state in it when
/// both run in one process.
fn shares_a_module(input: &EliminationRankInput<'_>, test: &Path) -> bool {
    input
        .graph
        .closure_from(test)
        .iter()
        .any(|f| f != test && !is_test_file(f) && input.reachable_files.contains(f))
}

/// A recorded solo failure of this PR on this test. In a one-PR batch that record is the
/// batch run itself, not a separate run, so it proves nothing beyond the batch failure.
fn solo_on_tip_failed_for(pr: u64, input: &EliminationRankInput<'_>) -> bool {
    input.case.arming_order.len() > 1
        && input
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

fn has_word(text: &str, word: &str) -> usize {
    text.match_indices(word)
        .filter(|(i, _)| {
            let before = text[..*i].chars().next_back();
            let after = text[i + word.len()..].chars().next();
            let ident = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            !ident(before) && !ident(after)
        })
        .count()
}

/// `Some(false)` when the change cannot affect the failing test's code: no code lines, or it
/// only defines names that nothing reachable uses. `None` when the change is not known.
fn change_is_effective(
    change: Option<&FileChange>,
    file: &Path,
    reach_text: &[(PathBuf, String)],
) -> Option<bool> {
    let change = change?;
    if change.code_lines == 0 {
        return Some(false);
    }
    if change.body_edit || change.names.is_empty() {
        return Some(true);
    }
    let used = |name: &String| {
        reach_text.iter().any(|(f, text)| {
            let n = has_word(text, name);
            if f == file {
                n >= 2
            } else {
                n >= 1
            }
        })
    };
    Some(change.names.iter().any(used))
}

fn score_pr(
    meta: &PullRequestMeta,
    input: &EliminationRankInput<'_>,
    entry: Option<&Path>,
    reach_text: &[(PathBuf, String)],
    called: &BTreeSet<String>,
) -> (f64, Vec<String>) {
    let mut score = 0.0;
    let mut reasons = Vec::new();
    let mut reachable_hits = 0u32;
    let changes = input.case.file_changes.get(&meta.number);
    let mut symbol_credited = false;
    for file in &meta.changed_files {
        let change = changes.and_then(|m| m.get(file));
        let effective = change_is_effective(change, file, reach_text);
        if input.reachable_files.contains(file) {
            match (effective, change) {
                (Some(false), _) => reasons.push(format!(
                    "{} changes nothing reachable code uses",
                    file.display()
                )),
                (_, Some(c)) => {
                    reachable_hits += 1;
                    let bonus = W_REACHABLE_LINE * c.code_lines.min(MAX_COUNTED_LINES) as f64;
                    score += W_REACHABLE_FILE + bonus;
                    reasons.push(format!(
                        "{} code line(s) changed in reachable {} (+{bonus:.0})",
                        c.code_lines,
                        file.display()
                    ));
                }
                (_, None) => {
                    reachable_hits += 1;
                    score += W_REACHABLE_FILE;
                }
            }
        }
        if !symbol_credited && effective != Some(false) && !called.is_empty() {
            let source = std::fs::read_to_string(input.workspace.join(file)).unwrap_or_default();
            if let Some(name) = called.iter().find(|n| defines(&source, n)) {
                symbol_credited = true;
                score += W_CALLED_SYMBOL;
                reasons.push(format!(
                    "defines {name}(), which the error line calls (+30)"
                ));
            }
        }
        if is_unmodeled_change_path(file) {
            score += W_UNMODELED_CHANGE;
            reasons.push(format!("unmodeled change: {}", file.display()));
        }
        if entry.is_some_and(|e| file != e) && is_test_file(file) && shares_a_module(input, file) {
            score += W_REACHABLE_FILE;
            reasons.push(format!(
                "test {} shares a module with the failing test",
                file.display()
            ));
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
    if let Some(w) = input.log_strong.get(&meta.number) {
        score += w;
        reasons.push(format!("log points at this PR directly (+{w:.0})"));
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
