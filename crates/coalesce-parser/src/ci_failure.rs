//! Parse CI failure references (pytest node IDs, test files, shards) and scan log text.

use std::path::{Path, PathBuf};

/// A failure identifier as reported by CI or `batch-blame` fixtures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureReference {
    pub kind: FailureKind,
    pub test_file: Option<PathBuf>,
    pub pytest_node: Option<String>,
    pub vitest_test: Option<String>,
    pub shard: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    PytestNode,
    VitestTest,
    TestFile,
    Shard,
    Unknown,
}

/// Canonical `batch_failed` key used in fixtures and live observation.
/// Pytest node ids match when equal, or when exactly one side has a `[param]` suffix.
pub fn pytest_node_ids_match(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let a_param = pytest_base_id(a).len() < a.len();
    let b_param = pytest_base_id(b).len() < b.len();
    if a_param && b_param {
        return false;
    }
    if a_param != b_param {
        return pytest_base_id(a) == pytest_base_id(b);
    }
    false
}

pub fn pytest_base_id(node_id: &str) -> &str {
    if let Some((file, name)) = node_id.split_once("::") {
        if file.contains(" > ") {
            return node_id;
        }
        if let Some(open) = name.find('[').filter(|_| name.ends_with(']')) {
            return &node_id[..file.len() + 2 + open];
        }
    }
    node_id
}

pub fn failure_reference_id(r: &FailureReference) -> String {
    if let Some(test) = &r.vitest_test {
        return test.clone();
    }
    if let Some(node) = &r.pytest_node {
        return node.clone();
    }
    if let Some(path) = &r.test_file {
        return path.to_string_lossy().into_owned();
    }
    if let Some(shard) = &r.shard {
        return shard.clone();
    }
    String::new()
}

pub fn parse_failure_reference(raw: &str) -> FailureReference {
    let trimmed = raw.trim();
    if trimmed.starts_with("shard-") {
        return FailureReference {
            kind: FailureKind::Shard,
            test_file: None,
            pytest_node: None,
            vitest_test: None,
            shard: Some(trimmed.to_string()),
        };
    }
    if let Some((path, selector)) = trimmed.split_once(" > ") {
        if has_vitest_source_extension(Path::new(path)) && !selector.trim().is_empty() {
            return FailureReference {
                kind: FailureKind::VitestTest,
                test_file: Some(PathBuf::from(path)),
                pytest_node: None,
                vitest_test: Some(trimmed.to_owned()),
                shard: None,
            };
        }
    }
    if let Some((path, node)) = trimmed.split_once("::") {
        if has_vitest_source_extension(Path::new(path)) && !node.trim().is_empty() {
            return FailureReference {
                kind: FailureKind::VitestTest,
                test_file: Some(PathBuf::from(path)),
                pytest_node: None,
                vitest_test: Some(format!("{path} > {}", node.trim())),
                shard: None,
            };
        }
        return FailureReference {
            kind: FailureKind::PytestNode,
            test_file: Some(PathBuf::from(path)),
            pytest_node: Some(trimmed.to_string()),
            vitest_test: None,
            shard: None,
        };
    }
    if trimmed.contains('/') || has_test_source_extension(Path::new(trimmed)) {
        return FailureReference {
            kind: FailureKind::TestFile,
            test_file: Some(PathBuf::from(trimmed)),
            pytest_node: None,
            vitest_test: None,
            shard: None,
        };
    }
    FailureReference {
        kind: FailureKind::Unknown,
        test_file: None,
        pytest_node: None,
        vitest_test: None,
        shard: None,
    }
}

pub fn has_vitest_source_extension(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts")
    )
}

/// Whether a path has a source extension used by the CI failure parser.
pub fn has_test_source_extension(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("py" | "rs" | "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts")
    )
}

/// A file location extracted from unstructured CI output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLocation {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// Collect pytest failures, node IDs, and `path:line:col` spans from CI log text.
pub fn scan_ci_log(text: &str) -> Vec<LogLocation> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();

    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("FAILED ") {
            let node = rest.split_whitespace().next().unwrap_or(rest);
            if let Some(file) = node.split("::").next() {
                push_location(&mut out, &mut seen, PathBuf::from(file), None, None);
            }
        }
        for cap in regex_like_path_line_col(line) {
            push_location(&mut out, &mut seen, cap.0, cap.1, cap.2);
        }
    }
    out
}

fn push_location(
    out: &mut Vec<LogLocation>,
    seen: &mut std::collections::BTreeSet<(String, Option<u32>)>,
    path: PathBuf,
    line: Option<u32>,
    column: Option<u32>,
) {
    let key = (path.display().to_string(), line);
    if seen.insert(key) {
        out.push(LogLocation { path, line, column });
    }
}

/// Lightweight `path:line:column` extraction without pulling in the `regex` crate.
fn regex_like_path_line_col(line: &str) -> Vec<(PathBuf, Option<u32>, Option<u32>)> {
    let mut results = Vec::new();
    for token in line.split_whitespace() {
        let token = token.trim_matches(|c| c == '(' || c == ')');
        let Some((path, rest)) = token.split_once(':') else {
            continue;
        };
        if !(path.contains('/') || path.ends_with(".py") || path.ends_with(".ts")) {
            continue;
        }
        let mut parts = rest.split(':');
        let line_no = parts.next().and_then(|s| s.parse().ok());
        let col = parts.next().and_then(|s| s.parse().ok());
        if line_no.is_some() {
            results.push((PathBuf::from(path), line_no, col));
        }
    }
    results
}

pub fn failure_entry_file(failure: &FailureReference) -> Option<&Path> {
    failure.test_file.as_deref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pytest_node() {
        let f = parse_failure_reference("tests/test_close_once.py::test_closed_once");
        assert_eq!(f.kind, FailureKind::PytestNode);
        assert_eq!(
            f.test_file.as_ref().map(|p| p.display().to_string()),
            Some("tests/test_close_once.py".into())
        );
    }

    #[test]
    fn nested_parameters_match_only_their_own_base_id() {
        let first = "tests/a.py::TestGroup::test_rows[rows[0]::large]";
        let second = "tests/a.py::TestGroup::test_rows[rows[1]::large]";
        assert!(pytest_node_ids_match(
            first,
            "tests/a.py::TestGroup::test_rows"
        ));
        assert!(!pytest_node_ids_match(first, second));
    }

    #[test]
    fn parses_ts_file() {
        let f = parse_failure_reference("tests/pins.test.ts");
        assert_eq!(f.kind, FailureKind::TestFile);
    }

    #[test]
    fn parses_shard() {
        let f = parse_failure_reference("shard-2");
        assert_eq!(f.kind, FailureKind::Shard);
        assert_eq!(f.shard.as_deref(), Some("shard-2"));
    }

    #[test]
    fn scans_pytest_log() {
        let log =
            "FAILED tests/test_manifest.py::test_every_test_file_is_listed - AssertionError\n";
        let locs = scan_ci_log(log);
        assert_eq!(locs.len(), 1);
        assert_eq!(locs[0].path, PathBuf::from("tests/test_manifest.py"));
    }
}
