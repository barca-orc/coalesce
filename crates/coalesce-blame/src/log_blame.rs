//! Implicate PRs from CI log paths and assertion tokens (folder scans, licence checks).

use crate::case::BatchBlameCase;
use crate::materialize::file_to_pr_map;
use coalesce_parser::digest_ci_log;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

fn quoted_path_tokens(log_text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in log_text.lines() {
        let mut rest = line;
        while let Some(start) = rest.find('\'') {
            rest = &rest[start + 1..];
            let Some(end) = rest.find('\'') else {
                break;
            };
            let token = &rest[..end];
            out.push(PathBuf::from(token));
            rest = &rest[end + 1..];
        }
    }
    out
}

pub fn log_implicated_prs(log_text: &str, case: &BatchBlameCase) -> Vec<u64> {
    if log_text.is_empty() {
        return Vec::new();
    }
    let owners = file_to_pr_map(case);
    let digest = digest_ci_log(log_text);
    let mut prs = BTreeSet::new();
    for loc in &digest.locations {
        if let Some(pr) = owners.get(&loc.path) {
            prs.insert(*pr);
        }
    }
    for path in quoted_path_tokens(log_text) {
        let lossy = path.to_string_lossy();
        if !lossy.contains('/') {
            continue;
        }
        if let Some(pr) = owners.get(&path) {
            prs.insert(*pr);
        }
    }
    prs.into_iter().collect()
}

/// PRs whose changed file's name (not path) is a quoted word in the log of a one-PR batch.
/// A bare word can be data (`KeyError: 'light'`), so this orders probes and never keeps a PR
/// the graph cleared.
pub fn log_word_prs(log_text: &str, case: &BatchBlameCase) -> Vec<u64> {
    let mut prs = BTreeSet::new();
    if case.arming_order.len() == 1 {
        let stems = stem_tokens_from_log(log_text);
        for pr_meta in &case.prs {
            for file in &pr_meta.changed_files {
                if let Some(stem) = file.file_stem().and_then(|s| s.to_str()) {
                    if stems.contains(stem) {
                        prs.insert(pr_meta.number);
                    }
                }
                if let Some(name) = file.file_name().and_then(|s| s.to_str()) {
                    if stems.contains(name) {
                        prs.insert(pr_meta.number);
                    }
                }
            }
        }
    }
    prs.into_iter().collect()
}

fn stem_tokens_from_log(log_text: &str) -> BTreeSet<String> {
    let mut stems = BTreeSet::new();
    for path in quoted_path_tokens(log_text) {
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            stems.insert(stem.to_string());
        }
        let s = path.to_string_lossy();
        if !s.contains('/') {
            stems.insert(s.to_string());
        }
    }
    stems
}

/// Pytest (`path.py:12: in f`) or Python (`File "path.py", line 12`) frame path.
fn frame_path(line: &str) -> Option<&str> {
    let t = line.trim_start();
    if let Some(rest) = t.strip_prefix("File \"") {
        return rest.split('"').next();
    }
    let (path, rest) = t.split_once(':')?;
    let is_source = [".py", ".ts", ".js", ".rs"]
        .iter()
        .any(|e| path.ends_with(e));
    (is_source
        && !path.contains(' ')
        && rest
            .split(':')
            .nth(1)
            .is_some_and(|r| r.trim_start().starts_with("in ")))
    .then_some(path)
}

/// Module named by an import error, as a path stem: `utils.legacy` → `utils/legacy`.
fn missing_module_stem(line: &str) -> Option<String> {
    for marker in ["No module named '", "Cannot find module '"] {
        if let Some(rest) = line.split(marker).nth(1) {
            let name = rest.split('\'').next()?;
            let name = name.trim_start_matches("./");
            return Some(if name.contains('/') {
                name.trim_end_matches(".ts")
                    .trim_end_matches(".js")
                    .to_string()
            } else {
                name.replace('.', "/")
            });
        }
    }
    None
}

/// Owner of a module an import error says is missing (e.g. deleted): the most direct cause.
pub const W_MISSING_MODULE_OWNER: f64 = 60.0;
/// A changed file's name is a quoted word in the log (one-PR batch): weak, ordering only.
pub const W_QUOTED_WORD_OWNER: f64 = 20.0;
/// Owner of the innermost frame before an error line.
pub const W_INNERMOST_FRAME_OWNER: f64 = 40.0;

/// Names called in an error line: `cost` in `E  +  where 6 = cost('none')`.
pub(crate) fn called_names(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    for (i, _) in line.match_indices('(') {
        let start = line[..i]
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .map_or(0, |p| p + 1);
        let name = &line[start..i];
        let after_dot = start > 0 && bytes[start - 1] == b'.';
        if name.len() > 1
            && !after_dot
            && name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        {
            out.push(name);
        }
    }
    out
}

pub(crate) fn defines(source: &str, name: &str) -> bool {
    source.lines().map(str::trim_start).any(|l| {
        let l = l.strip_prefix("export ").unwrap_or(l);
        let l = l.strip_prefix("pub ").unwrap_or(l);
        let l = l.strip_prefix("async ").unwrap_or(l);
        ["def ", "function ", "fn ", "class "].iter().any(|kw| {
            l.strip_prefix(kw).is_some_and(|r| {
                r.strip_prefix(name)
                    .is_some_and(|r| r.starts_with('(') || r.starts_with(':') || r.starts_with('<'))
            })
        }) || ["const ", "let "].iter().any(|kw| {
            l.strip_prefix(kw)
                .and_then(|r| r.strip_prefix(name))
                .is_some_and(|r| r.trim_start().starts_with('='))
        })
    })
}

/// PRs the log points at most directly, with a weight each (the larger signal wins).
pub fn log_strong_prs(log_text: &str, case: &BatchBlameCase) -> BTreeMap<u64, f64> {
    let owners = file_to_pr_map(case);
    let mut prs: BTreeMap<u64, f64> = BTreeMap::new();
    let mut credit = |pr: u64, w: f64| {
        let slot = prs.entry(pr).or_insert(0.0);
        *slot = slot.max(w);
    };
    for pr in log_word_prs(log_text, case) {
        credit(pr, W_QUOTED_WORD_OWNER);
    }
    let mut last_frame: Option<&str> = None;
    for line in log_text.lines() {
        if let Some(path) = frame_path(line) {
            last_frame = Some(path);
            continue;
        }
        if line.starts_with("E ") {
            // An import error's innermost frame is the importer, not the cause.
            let frame = last_frame.filter(|_| missing_module_stem(line).is_none());
            if let Some(pr) = frame.and_then(|p| owners.get(&PathBuf::from(p))) {
                credit(*pr, W_INNERMOST_FRAME_OWNER);
            }
            last_frame = None;
        }
        if let Some(stem) = missing_module_stem(line) {
            for (file, pr) in &owners {
                let f = file.to_string_lossy();
                let f = f.trim_end_matches("/__init__.py");
                let bare = f.rsplit_once('.').map_or(f, |(b, _)| b);
                if bare == stem || bare.ends_with(&format!("/{stem}")) {
                    credit(*pr, W_MISSING_MODULE_OWNER);
                }
            }
        }
    }
    prs
}

/// Prefer [`crate::blame::apply_log_to_blame_ranks`] when a workspace is available (re-ranks).
pub fn merge_log_blame(
    blamed: &mut [crate::blame::BlameResult],
    case: &BatchBlameCase,
    log_text: &str,
) {
    let log_prs = log_implicated_prs(log_text, case);
    if log_prs.is_empty() {
        return;
    }
    for row in blamed.iter_mut() {
        if !row.implicated_prs.contains(&log_prs[0]) {
            row.implicated_prs.extend(log_prs.iter().copied());
            row.implicated_prs.sort();
            row.implicated_prs.dedup();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::case::{BatchBlameCase, ObservedFailures, PullRequestMeta};

    fn two_pr_case(a: &str, b: &str) -> BatchBlameCase {
        BatchBlameCase {
            id: "t".into(),
            language: "python".into(),
            summary: String::new(),
            arming_order: vec![1, 2],
            prs: vec![
                PullRequestMeta {
                    number: 1,
                    title: String::new(),
                    changed_files: vec![PathBuf::from(a)],
                },
                PullRequestMeta {
                    number: 2,
                    title: String::new(),
                    changed_files: vec![PathBuf::from(b)],
                },
            ],
            observed: ObservedFailures::default(),
            materialize: Default::default(),
            base_fixture_files: Default::default(),
            file_changes: Default::default(),
        }
    }

    #[test]
    fn called_names_and_definitions() {
        assert_eq!(called_names("E    +  where 6 = cost('none')"), vec!["cost"]);
        assert!(called_names("E   x = obj.cost(1)").is_empty());
        assert!(defines("def cost(kind):\n    return 1\n", "cost"));
        assert!(defines("export const cost = (k) => 1;\n", "cost"));
        assert!(!defines("POSTCODES = {}\n", "cost"));
    }

    #[test]
    fn innermost_frame_and_missing_module_owners() {
        let log = "billing/invoice.py:5: in invoice\n    x\nbilling/currency.py:5: in symbol\n    return S[c]\nE   KeyError: 'eur'\n";
        let case = two_pr_case("billing/currency.py", "billing/invoice.py");
        let got = log_strong_prs(log, &case);
        assert_eq!(got.keys().copied().collect::<Vec<_>>(), vec![1]);
        let log = "billing/helper.py:1: in <module>\nE   ModuleNotFoundError: No module named 'utils.legacy'\n";
        let case = two_pr_case("utils/legacy.py", "billing/helper.py");
        let got = log_strong_prs(log, &case);
        assert_eq!(got.keys().copied().collect::<Vec<_>>(), vec![1], "{got:?}");
    }

    #[test]
    fn licence_line_log_implicates_whelk_pr() {
        let log = "FAILED tests/test_licence_line.py::test_every_file_has_the_licence_line - AssertionError: no licence line: ['tidepool/whelk.py']\n";
        let case = BatchBlameCase {
            id: "t".into(),
            language: "python".into(),
            summary: String::new(),
            arming_order: vec![63],
            prs: vec![PullRequestMeta {
                number: 63,
                title: String::new(),
                changed_files: vec![PathBuf::from("tidepool/whelk.py")],
            }],
            observed: ObservedFailures::default(),
            materialize: Default::default(),
            base_fixture_files: Default::default(),
            file_changes: Default::default(),
        };
        let prs = log_implicated_prs(log, &case);
        assert_eq!(prs, vec![63]);
    }
}
