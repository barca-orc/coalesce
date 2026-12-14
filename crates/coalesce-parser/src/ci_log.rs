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

/// A pytest id from the text after `FAILED `/`ERROR `: up to the closing `]` of its
/// parameters (which may hold spaces), else up to ` - ` or the end.
fn pytest_id(rest: &str) -> &str {
    let rest = rest.trim();
    if let (Some(open), Some(close)) = (rest.find('['), rest.find(']')) {
        if open < close && !rest[..open].contains(' ') {
            return &rest[..=close];
        }
    }
    let end = rest.find(" - ").unwrap_or(rest.len());
    rest[..end].split_whitespace().next().unwrap_or("")
}

fn is_test_file(path: &str) -> bool {
    [".test.", ".spec."].iter().any(|m| path.contains(m))
        || path
            .rsplit('/')
            .next()
            .is_some_and(|n| n.starts_with("test_"))
}

/// Vitest/Jest summary line ` FAIL  tests/a.test.ts > suite > name`: the test file.
fn vitest_failed_file(line: &str) -> Option<&str> {
    let rest = line
        .strip_prefix(' ')
        .unwrap_or(line)
        .strip_prefix("FAIL ")?;
    let path = rest
        .trim_start()
        .split(" > ")
        .next()?
        .split_whitespace()
        .next()?;
    is_test_file(path).then_some(path)
}

/// Parse free-form CI output into failures and file locations.
///
/// Summary lines start in column 0 (pytest) or column 1 (Vitest); an indented `FAILED` line
/// printed by a test is output, not a failure.
pub fn digest_ci_log(text: &str) -> CiLogDigest {
    let mut primary_failures = Vec::new();
    let mut seen_nodes = std::collections::BTreeSet::new();
    let mut add = |node: &str| {
        if !node.is_empty() && seen_nodes.insert(node.to_string()) {
            primary_failures.push(parse_failure_reference(node));
        }
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("FAILED ") {
            add(pytest_id(rest));
        } else if let Some(rest) = line.strip_prefix("ERROR ") {
            add(pytest_id(rest));
        } else if let Some(file) = vitest_failed_file(line) {
            add(file);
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

    fn ids(log: &str) -> Vec<String> {
        digest_ci_log(log)
            .primary_failures
            .iter()
            .map(crate::failure_reference_id)
            .collect()
    }

    #[test]
    fn vitest_fail_lines_name_the_test_file() {
        let log = " FAIL  tests/total.test.ts > total > adds tax\nsrc/rates.ts:3:7\n";
        assert_eq!(ids(log), vec!["tests/total.test.ts"]);
    }

    #[test]
    fn pytest_ids_with_spaces_in_parameters_are_kept_whole() {
        let log = "FAILED tests/test_a.py::test_x[big order] - AssertionError: no\n";
        assert_eq!(ids(log), vec!["tests/test_a.py::test_x[big order]"]);
        let log = "FAILED tests/test_a.py::test_y - assert 1 == 2\n";
        assert_eq!(ids(log), vec!["tests/test_a.py::test_y"]);
    }

    #[test]
    fn indented_failed_lines_are_test_output() {
        let log = "    FAILED tests/test_b.py::printed_by_a_test\nFAILED tests/test_a.py::real\n";
        assert_eq!(ids(log), vec!["tests/test_a.py::real"]);
    }
}
