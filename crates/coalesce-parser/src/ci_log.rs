//! Structured digest of **already-fetched** CI stdout/stderr (no network).

use crate::ci_failure::{parse_failure_reference, scan_ci_log, FailureReference, LogLocation};

/// Parsed view of a CI log blob. Acquisition (Depot, `gh run view`, etc.) stays in effects ports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CiLogDigest {
    /// `FAILED …` pytest / test file lines.
    pub primary_failures: Vec<FailureReference>,
    /// File paths (and optional line:col) seen in tracebacks and summaries.
    pub locations: Vec<LogLocation>,
}

/// Parse free-form CI output into failures and file locations.
pub fn digest_ci_log(text: &str) -> CiLogDigest {
    let mut primary_failures = Vec::new();
    let mut seen_nodes = std::collections::BTreeSet::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("FAILED ") {
            let node = rest
                .split_whitespace()
                .next()
                .unwrap_or(rest)
                .trim_end_matches(" -");
            if seen_nodes.insert(node.to_string()) {
                primary_failures.push(parse_failure_reference(node));
            }
        }
        if let Some(rest) = trimmed.strip_prefix("ERROR ") {
            let node = rest.split_whitespace().next().unwrap_or(rest);
            if seen_nodes.insert(node.to_string()) {
                primary_failures.push(parse_failure_reference(node));
            }
        }
    }
    let locations = scan_ci_log(text);
    CiLogDigest {
        primary_failures,
        locations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_collects_failed_and_traceback() {
        let log = r"
FAILED tests/test_close_once.py::test_closed_once - AssertionError
tests/test_close_once.py:9: AssertionError
shop/orders.py:4: TypeError
";
        let d = digest_ci_log(log);
        assert_eq!(d.primary_failures.len(), 1);
        assert!(d.locations.iter().any(|l| l.path.ends_with("orders.py")));
    }
}
