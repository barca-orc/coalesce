//! Implicate PRs from CI log paths and assertion tokens (folder scans, licence checks).

use crate::case::BatchBlameCase;
use crate::materialize::file_to_pr_map;
use coalesce_parser::digest_ci_log;
use std::collections::BTreeSet;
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
        };
        let prs = log_implicated_prs(log, &case);
        assert_eq!(prs, vec![63]);
    }
}
